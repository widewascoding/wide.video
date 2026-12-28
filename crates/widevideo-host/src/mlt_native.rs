//! In-process MLT frame rendering.
//!
//! Spawning melt.exe for every preview still pays process start, DLL loading
//! and module registration again on each call. When the resolved melt.exe
//! sits in a portable runtime layout (the MLT DLL beside it, modules in
//! ../lib/mlt and data in ../share/mlt), this module loads MLT once and
//! pulls frames directly through its C API. The runtime stays initialized for
//! the lifetime of the host process and calls are serialized through a mutex.
//!
//! Every failure returns None; media::render_frame_png then falls back to
//! spawning melt exactly as before.

use std::path::Path;

/// MLT services from the bundled Qt 6 module. Those user-interface-backed
/// producers and filters (title clips, rich text, Qt transitions/filters)
/// expect a Qt application context that the headless host process does not
/// provide and can abort or hang the process instead of failing gracefully.
/// Projects containing any of them stay on the `melt` subprocess path.
const QT_GUI_SERVICES: &[&str] = &[
    "qimage",
    "qtext",
    "kdenlivetitle",
    "qtblend",
    "qtblend_mode",
    "qtcrop",
    "audiowaveform",
    "audiolevelgraph",
    "dropshadow",
    "gpsgraphic",
    "gpstext",
    "lightshow",
    "audiospectrum",
    "typewriter",
    "vqm",
];

/// True when the project XML declares any `mlt_service` from the Qt module.
fn xml_uses_qt_gui_services(xml: &str) -> bool {
    let mut search = xml;
    while let Some(start) = search.find("<property") {
        let after = &search[start + "<property".len()..];
        let Some(gt) = after.find('>') else {
            break;
        };
        let attrs = &after[..gt];
        let body = &after[gt + 1..];
        if (attrs.contains("name=\"mlt_service\"") || attrs.contains("name='mlt_service'"))
            && body.find('<').is_some_and(|lt| {
                let value = body[..lt].trim();
                QT_GUI_SERVICES
                    .iter()
                    .any(|service| value.eq_ignore_ascii_case(service))
            })
        {
            return true;
        }
        search = body;
    }
    false
}

fn project_uses_qt_gui_services(project: &Path) -> bool {
    match std::fs::read(project) {
        Ok(bytes) => xml_uses_qt_gui_services(&String::from_utf8_lossy(&bytes)),
        // Unreadable projects fall through to the engine, whose producer
        // creation fails and lets the caller's melt fallback report the error.
        Err(_) => false,
    }
}

/// Size of a frame written by the in-process renderer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NativeImage {
    pub width: u32,
    pub height: u32,
}

/// Set WIDEVIDEO_NATIVE_MLT=0 to force the melt subprocess path (useful
/// for troubleshooting or comparing output).
fn native_disabled() -> bool {
    match std::env::var("WIDEVIDEO_NATIVE_MLT") {
        Ok(value) => matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "off" | "no"
        ),
        Err(_) => false,
    }
}

/// Try to render one project frame to a PNG with the MLT runtime that sits
/// beside melt.
///
/// size requests a specific output frame size (draft previews, scope
/// analysis, contact-sheet tiles); None renders at the project's own
/// profile size. Returns None when no compatible runtime is available or the
/// frame could not be produced, and the caller must fall back to melt.
pub(crate) fn render_frame_png(
    melt: &Path,
    project: &Path,
    frame: i64,
    out: &Path,
    size: Option<(u32, u32)>,
) -> Option<NativeImage> {
    if native_disabled() || frame < 0 || frame > i64::from(i32::MAX) {
        return None;
    }
    if project_uses_qt_gui_services(project) {
        return None;
    }
    #[cfg(windows)]
    {
        windows_impl::render_frame_png(melt, project, frame, out, size)
    }
    #[cfg(not(windows))]
    {
        let _ = (melt, project, frame, out, size);
        None
    }
}

#[cfg(windows)]
mod windows_impl {
    use super::NativeImage;
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::{Mutex, OnceLock};

    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExW(
            lpLibFileName: *const u16,
            hFile: *mut c_void,
            dwFlags: u32,
        ) -> *mut c_void;
        fn GetProcAddress(hModule: *mut c_void, lpProcName: *const c_char) -> *mut c_void;
        fn SetDllDirectoryW(lpPathName: *const u16) -> i32;
    }

    const LOAD_WITH_ALTERED_SEARCH_PATH: u32 = 0x8;
    const MLT_IMAGE_RGB: c_int = 1;
    const MLT_LOG_ERROR: c_int = 2;

    /// Matches struct mlt_profile_s from MLT's mlt_profile.h. The XML
    /// producer updates the passed profile in place from the project's
    /// profile element before the producer is returned.
    #[repr(C)]
    struct MltProfile {
        description: *mut c_char,
        frame_rate_num: c_int,
        frame_rate_den: c_int,
        width: c_int,
        height: c_int,
        progressive: c_int,
        sample_aspect_num: c_int,
        sample_aspect_den: c_int,
        display_aspect_num: c_int,
        display_aspect_den: c_int,
        colorspace: c_int,
        is_explicit: c_int,
    }

    type FactoryInit = unsafe extern "C" fn(*const c_char) -> *mut c_void;
    type FactoryProducer =
        unsafe extern "C" fn(*mut MltProfile, *const c_char, *const c_void) -> *mut c_void;
    type ProfileInit = unsafe extern "C" fn(*const c_char) -> *mut MltProfile;
    type ProfileClose = unsafe extern "C" fn(*mut MltProfile);
    type ProducerService = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
    type ProducerSeek = unsafe extern "C" fn(*mut c_void, c_int) -> c_int;
    type ServiceGetFrame = unsafe extern "C" fn(*mut c_void, *mut *mut c_void, c_int) -> c_int;
    type FrameGetImage = unsafe extern "C" fn(
        *mut c_void,
        *mut *mut u8,
        *mut c_int,
        *mut c_int,
        *mut c_int,
        c_int,
    ) -> c_int;
    type CloseVoid = unsafe extern "C" fn(*mut c_void);
    type LogSetLevel = unsafe extern "C" fn(c_int);

    #[derive(Clone, Copy)]
    struct Api {
        factory_init: FactoryInit,
        factory_producer: FactoryProducer,
        profile_init: ProfileInit,
        profile_close: ProfileClose,
        producer_service: ProducerService,
        producer_seek: ProducerSeek,
        producer_close: CloseVoid,
        service_get_frame: ServiceGetFrame,
        frame_get_image: FrameGetImage,
        frame_close: CloseVoid,
        log_set_level: LogSetLevel,
    }

    impl Api {
        unsafe fn load(module: *mut c_void) -> Option<Self> {
            Some(Self {
                factory_init: export(module, b"mlt_factory_init\0")?,
                factory_producer: export(module, b"mlt_factory_producer\0")?,
                profile_init: export(module, b"mlt_profile_init\0")?,
                profile_close: export(module, b"mlt_profile_close\0")?,
                producer_service: export(module, b"mlt_producer_service\0")?,
                producer_seek: export(module, b"mlt_producer_seek\0")?,
                producer_close: export(module, b"mlt_producer_close\0")?,
                service_get_frame: export(module, b"mlt_service_get_frame\0")?,
                frame_get_image: export(module, b"mlt_frame_get_image\0")?,
                frame_close: export(module, b"mlt_frame_close\0")?,
                log_set_level: export(module, b"mlt_log_set_level\0")?,
            })
        }
    }

    unsafe fn export<T: Copy>(module: *mut c_void, name: &[u8]) -> Option<T> {
        let address = GetProcAddress(module, name.as_ptr() as *const c_char);
        if address.is_null() {
            return None;
        }
        Some(std::mem::transmute_copy(&address))
    }

    struct Engine {
        api: Api,
    }

    #[derive(Default)]
    struct State {
        /// Runtime directory the engine was initialized for (or attempted for).
        key: Option<PathBuf>,
        engine: Option<Engine>,
    }

    fn state() -> &'static Mutex<State> {
        static STATE: OnceLock<Mutex<State>> = OnceLock::new();
        STATE.get_or_init(|| Mutex::new(State::default()))
    }

    struct RuntimePaths {
        bin_dir: PathBuf,
        repo_dir: PathBuf,
        share_dir: PathBuf,
        dll: PathBuf,
    }

    fn runtime_layout(melt: &Path) -> Option<RuntimePaths> {
        let bin_dir = melt.parent()?;
        if bin_dir.as_os_str().is_empty() {
            return None;
        }
        let parent = bin_dir.parent()?;
        let dll = bin_dir.join("libmlt-7.dll");
        let repo_dir = parent.join("lib").join("mlt");
        let share_dir = parent.join("share").join("mlt");
        if dll.is_file() && repo_dir.is_dir() && share_dir.is_dir() {
            Some(RuntimePaths {
                bin_dir: bin_dir.to_path_buf(),
                repo_dir,
                share_dir,
                dll,
            })
        } else {
            None
        }
    }

    fn wide(path: &Path) -> Option<Vec<u16>> {
        Some(
            path.to_str()?
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect(),
        )
    }

    impl Engine {
        fn init(paths: &RuntimePaths) -> Option<Self> {
            let dll_wide = wide(&paths.dll)?;
            let bin_wide = wide(&paths.bin_dir)?;
            let repo_c = CString::new(paths.repo_dir.to_str()?).ok()?;
            let share_str = paths.share_dir.to_str()?;
            unsafe {
                let module = LoadLibraryExW(
                    dll_wide.as_ptr(),
                    ptr::null_mut(),
                    LOAD_WITH_ALTERED_SEARCH_PATH,
                );
                if module.is_null() {
                    return None;
                }
                // Modules under lib/mlt load FFmpeg/Qt DLLs by name from
                // media/bin, so make that directory the DLL search directory
                // before the repository loads any modules.
                if SetDllDirectoryW(bin_wide.as_ptr()) == 0 {
                    return None;
                }
                let api = Api::load(module)?;
                (api.log_set_level)(MLT_LOG_ERROR);

                // mlt_factory_init reads MLT_DATA from the environment once to
                // locate presets and lumas. Point it at the bundled data dir
                // for initialization, then restore the process environment so
                // child processes are unaffected.
                let previous = std::env::var_os("MLT_DATA");
                std::env::set_var("MLT_DATA", share_str);
                let repository = (api.factory_init)(repo_c.as_ptr());
                match previous {
                    Some(value) => std::env::set_var("MLT_DATA", value),
                    None => std::env::remove_var("MLT_DATA"),
                }
                if repository.is_null() {
                    return None;
                }
                Some(Self { api })
            }
        }

        fn render(
            &self,
            project: &Path,
            frame: i64,
            out: &Path,
            size: Option<(u32, u32)>,
        ) -> Option<NativeImage> {
            if frame < 0 || frame > i64::from(i32::MAX) {
                return None;
            }
            let project = if project.is_absolute() {
                project.to_path_buf()
            } else {
                std::env::current_dir().ok()?.join(project)
            };
            let project_c = CString::new(project.to_str()?).ok()?;
            let service_c = CString::new("xml").ok()?;
            let api = &self.api;
            unsafe {
                let profile = (api.profile_init)(ptr::null());
                if profile.is_null() {
                    return None;
                }
                let producer = (api.factory_producer)(
                    profile,
                    service_c.as_ptr(),
                    project_c.as_ptr() as *const c_void,
                );
                if producer.is_null() {
                    (api.profile_close)(profile);
                    return None;
                }
                let result = self.pull_frame(profile, producer, frame as c_int, out, size);
                (api.producer_close)(producer);
                (api.profile_close)(profile);
                result
            }
        }

        unsafe fn pull_frame(
            &self,
            profile: *mut MltProfile,
            producer: *mut c_void,
            frame: c_int,
            out: &Path,
            size: Option<(u32, u32)>,
        ) -> Option<NativeImage> {
            let api = &self.api;
            let profile_width = (*profile).width;
            let profile_height = (*profile).height;
            if profile_width <= 0 || profile_height <= 0 {
                return None;
            }
            let (target_width, target_height) =
                size.unwrap_or((profile_width as u32, profile_height as u32));
            if target_width == 0
                || target_height == 0
                || target_width > i32::MAX as u32
                || target_height > i32::MAX as u32
            {
                return None;
            }
            // XML projects carry absolute timeline positions in the windowed
            // XML that previews and scopes render, so seek to the frame
            // directly on the top-level producer.
            if (api.producer_seek)(producer, frame) != 0 {
                return None;
            }
            let service = (api.producer_service)(producer);
            if service.is_null() {
                return None;
            }
            let mut mlt_frame: *mut c_void = ptr::null_mut();
            if (api.service_get_frame)(service, &mut mlt_frame, 0) != 0 || mlt_frame.is_null() {
                return None;
            }
            let rendered = (|| {
                let mut format = MLT_IMAGE_RGB;
                let mut width = target_width as c_int;
                let mut height = target_height as c_int;
                let mut image: *mut u8 = ptr::null_mut();
                let error = (api.frame_get_image)(
                    mlt_frame,
                    &mut image,
                    &mut format,
                    &mut width,
                    &mut height,
                    1,
                );
                if error != 0 || image.is_null() || format != MLT_IMAGE_RGB {
                    return None;
                }
                if width != target_width as c_int || height != target_height as c_int {
                    return None;
                }
                let len = (width as usize)
                    .checked_mul(height as usize)?
                    .checked_mul(3)?;
                let rgb = std::slice::from_raw_parts(image, len);
                match write_png_rgb(out, width as u32, height as u32, rgb) {
                    Ok(()) => Some(NativeImage {
                        width: width as u32,
                        height: height as u32,
                    }),
                    Err(_) => {
                        let _ = std::fs::remove_file(out);
                        None
                    }
                }
            })();
            (api.frame_close)(mlt_frame);
            rendered
        }
    }

    pub(super) fn render_frame_png(
        melt: &Path,
        project: &Path,
        frame: i64,
        out: &Path,
        size: Option<(u32, u32)>,
    ) -> Option<NativeImage> {
        let paths = runtime_layout(melt)?;
        let mut state = state().lock().unwrap_or_else(|err| err.into_inner());
        if state.key.is_none() {
            state.key = Some(paths.bin_dir.clone());
            state.engine = Engine::init(&paths);
        } else if state.key.as_deref() != Some(paths.bin_dir.as_path()) {
            return None;
        }
        let engine = state.engine.as_ref()?;
        engine.render(project, frame, out, size)
    }

    // -----------------------------------------------------------------------
    // Minimal PNG writer (8-bit RGB, stored deflate blocks)
    // -----------------------------------------------------------------------

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xffff_ffffu32;
        for &byte in data {
            crc ^= u32::from(byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    fn adler32(data: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &byte in data {
            a = (a + u32::from(byte)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }

    fn png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let mut crc_input = Vec::with_capacity(4 + data.len());
        crc_input.extend_from_slice(kind);
        crc_input.extend_from_slice(data);
        out.extend_from_slice(&crc32(&crc_input).to_be_bytes());
    }

    fn write_png_rgb(path: &Path, width: u32, height: u32, rgb: &[u8]) -> std::io::Result<()> {
        let row = width as usize * 3;
        if rgb.len() != row * height as usize {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "RGB buffer does not match image dimensions",
            ));
        }
        let mut raw = Vec::with_capacity((row + 1) * height as usize);
        for y in 0..height as usize {
            raw.push(0u8); // filter type: none
            raw.extend_from_slice(&rgb[y * row..(y + 1) * row]);
        }
        let mut idat = Vec::with_capacity(raw.len() + 6);
        idat.extend_from_slice(&[0x78, 0x01]); // zlib header, no preset dictionary
        let mut offset = 0usize;
        loop {
            let n = (raw.len() - offset).min(65535);
            let final_block = offset + n == raw.len();
            idat.push(if final_block { 0x01 } else { 0x00 }); // stored deflate block
            idat.extend_from_slice(&(n as u16).to_le_bytes());
            idat.extend_from_slice(&(!(n as u16)).to_le_bytes());
            idat.extend_from_slice(&raw[offset..offset + n]);
            offset += n;
            if final_block {
                break;
            }
        }
        idat.extend_from_slice(&adler32(&raw).to_be_bytes());

        let mut out = Vec::with_capacity(idat.len() + 64);
        out.extend_from_slice(&[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&width.to_be_bytes());
        ihdr.extend_from_slice(&height.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]); // 8-bit truecolour RGB
        png_chunk(&mut out, b"IHDR", &ihdr);
        png_chunk(&mut out, b"IDAT", &idat);
        png_chunk(&mut out, b"IEND", &[]);
        std::fs::write(path, out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use super::super::{render_frame_png as render_frame_png_checked, xml_uses_qt_gui_services};

        /// Decode the stored-deflate PNGs this module writes and return RGB.
        fn decode_own_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
            assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
            let mut offset = 8;
            let mut width = 0u32;
            let mut height = 0u32;
            let mut idat = Vec::new();
            while offset + 12 <= bytes.len() {
                let len = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
                let kind = &bytes[offset + 4..offset + 8];
                let data = &bytes[offset + 8..offset + 8 + len];
                let stored_crc = u32::from_be_bytes(
                    bytes[offset + 8 + len..offset + 12 + len].try_into().unwrap(),
                );
                let mut crc_input = Vec::new();
                crc_input.extend_from_slice(kind);
                crc_input.extend_from_slice(data);
                assert_eq!(stored_crc, crc32(&crc_input), "chunk CRC");
                match kind {
                    b"IHDR" => {
                        width = u32::from_be_bytes(data[0..4].try_into().unwrap());
                        height = u32::from_be_bytes(data[4..8].try_into().unwrap());
                        assert_eq!(&data[8..13], &[8, 2, 0, 0, 0]);
                    }
                    b"IDAT" => idat.extend_from_slice(data),
                    b"IEND" => break,
                    _ => {}
                }
                offset += 12 + len;
            }
            assert_eq!(&idat[..2], &[0x78, 0x01]);
            let mut raw = Vec::new();
            let mut pos = 2;
            loop {
                let header = idat[pos];
                assert_eq!(header & 0b110, 0, "stored deflate block");
                let len = u16::from_le_bytes([idat[pos + 1], idat[pos + 2]]) as usize;
                let nlen = u16::from_le_bytes([idat[pos + 3], idat[pos + 4]]);
                assert_eq!(nlen, !(len as u16));
                raw.extend_from_slice(&idat[pos + 5..pos + 5 + len]);
                pos += 5 + len;
                if header & 1 == 1 {
                    break;
                }
            }
            let expected_adler =
                u32::from_be_bytes(idat[pos..pos + 4].try_into().unwrap());
            assert_eq!(expected_adler, adler32(&raw));
            let row = width as usize * 3;
            let mut rgb = Vec::new();
            for y in 0..height as usize {
                assert_eq!(raw[y * (row + 1)], 0, "filter byte");
                rgb.extend_from_slice(&raw[y * (row + 1) + 1..(y + 1) * (row + 1)]);
            }
            (width, height, rgb)
        }

        #[test]
        fn png_writer_roundtrips_rgb_pixels() {
            let dir = std::env::temp_dir().join(format!(
                "widevideo-mlt-native-png-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("tile.png");
            let (w, h) = (4u32, 3u32);
            let mut rgb = Vec::new();
            for i in 0..(w * h * 3) {
                rgb.push((i * 37 % 251) as u8);
            }
            write_png_rgb(&path, w, h, &rgb).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let (dw, dh, decoded) = decode_own_png(&bytes);
            assert_eq!((dw, dh), (w, h));
            assert_eq!(decoded, rgb);
            // Reject mismatched buffers rather than writing a corrupt PNG.
            assert!(write_png_rgb(&path, w, h, &rgb[..rgb.len() - 1]).is_err());
            let _ = std::fs::remove_dir_all(&dir);
        }

        fn temp_dir(tag: &str) -> PathBuf {
            let dir = std::env::temp_dir().join(format!(
                "widevideo-mlt-native-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        }

        fn png_dimensions(bytes: &[u8]) -> (u32, u32) {
            assert!(bytes.len() > 24, "PNG too short: {} bytes", bytes.len());
            assert_eq!(&bytes[..8], &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a]);
            assert_eq!(&bytes[12..16], b"IHDR");
            (
                u32::from_be_bytes(bytes[16..20].try_into().unwrap()),
                u32::from_be_bytes(bytes[20..24].try_into().unwrap()),
            )
        }

        #[test]
        fn runtime_layout_requires_mlt_directories() {
            let dir = temp_dir("layout");
            let bin = dir.join("bin");
            std::fs::create_dir_all(&bin).unwrap();
            let melt = bin.join("melt.exe");
            std::fs::write(&melt, b"stub").unwrap();
            assert!(runtime_layout(&melt).is_none());
            std::fs::create_dir_all(dir.join("lib").join("mlt")).unwrap();
            assert!(runtime_layout(&melt).is_none());
            std::fs::create_dir_all(dir.join("share").join("mlt")).unwrap();
            assert!(runtime_layout(&melt).is_none());
            std::fs::write(bin.join("libmlt-7.dll"), b"stub").unwrap();
            assert!(runtime_layout(&melt).is_some());
            let _ = std::fs::remove_dir_all(&dir);
        }

        /// Loads the resolved MLT runtime once and pulls several frames
        /// through the persistent engine. Skipped when no portable runtime
        /// or corpus project is available.
        #[test]
        fn native_engine_renders_draft_and_full_size_frames() {
            if super::super::native_disabled() {
                eprintln!("skipping native engine test: WIDEVIDEO_NATIVE_MLT disables it");
                return;
            }
            let melt = crate::media::resolve_tool(None, "WIDEVIDEO_MELT", "melt.exe", "melt.exe");
            if runtime_layout(&melt).is_none() {
                eprintln!("skipping native engine test: no portable MLT runtime at {}", melt.display());
                return;
            }
            let project = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("..")
                .join("..")
                .join("tests")
                .join("corpus")
                .join("kdenlive-dataset")
                .join("av.kdenlive");
            if !project.is_file() {
                eprintln!("skipping native engine test: corpus project missing");
                return;
            }
            let dir = temp_dir("engine");

            let draft_out = dir.join("frame-0.png");
            let image = render_frame_png_checked(&melt, &project, 0, &draft_out, Some((160, 90)))
                .expect("native draft render");
            assert_eq!((image.width, image.height), (160, 90));
            let bytes = std::fs::read(&draft_out).unwrap();
            assert_eq!(png_dimensions(&bytes), (160, 90));

            // A second call reuses the initialized runtime and seeks to a
            // different timeline position.
            let later_out = dir.join("frame-25.png");
            let image = render_frame_png_checked(&melt, &project, 25, &later_out, Some((160, 90)))
                .expect("native second render");
            assert_eq!((image.width, image.height), (160, 90));
            assert_eq!(png_dimensions(&std::fs::read(&later_out).unwrap()), (160, 90));

            // No explicit size renders at the project's own profile size.
            let full_out = dir.join("frame-full.png");
            let image = render_frame_png_checked(&melt, &project, 0, &full_out, None)
                .expect("native full-size render");
            assert_eq!((image.width, image.height), (1920, 1080));
            assert_eq!(png_dimensions(&std::fs::read(&full_out).unwrap()), (1920, 1080));

            // A missing project fails cleanly without leaving an output file.
            let missing_out = dir.join("missing.png");
            assert!(render_frame_png_checked(
                &melt,
                &dir.join("does-not-exist.kdenlive"),
                0,
                &missing_out,
                Some((160, 90))
            )
            .is_none());
            assert!(!missing_out.exists());

            // A directory that is not a portable runtime falls back to None.
            let plain = temp_dir("plain");
            let plain_melt = plain.join("melt.exe");
            std::fs::write(&plain_melt, b"stub").unwrap();
            assert!(render_frame_png_checked(&plain_melt, &project, 0, &dir.join("plain.png"), Some((160, 90))).is_none());

            // Projects with Qt-module services (title clips) skip the native
            // engine so melt handles them in its own Qt context.
            let title_project = dir.join("title.kdenlive");
            std::fs::write(
                &title_project,
                "<mlt><profile width=\"1920\" height=\"1080\"/><producer id=\"p\"><property name=\"mlt_service\">kdenlivetitle</property></producer></mlt>",
            )
            .unwrap();
            assert!(render_frame_png_checked(&melt, &title_project, 0, &dir.join("title.png"), Some((160, 90))).is_none());

            let _ = std::fs::remove_dir_all(&dir);
            let _ = std::fs::remove_dir_all(&plain);
        }

        #[test]
        fn qt_gui_service_detection_scans_property_elements() {
            assert!(!xml_uses_qt_gui_services(
                "<mlt><producer><property name=\"mlt_service\">avformat-novalidate</property></producer></mlt>"
            ));
            assert!(xml_uses_qt_gui_services(
                "<mlt><producer><property name=\"mlt_service\">kdenlivetitle</property></producer></mlt>"
            ));
            assert!(xml_uses_qt_gui_services(
                "<mlt>\n  <producer>\n    <property name='mlt_service'>\n      QTBLEND\n    </property>\n  </producer>\n</mlt>"
            ));
            assert!(xml_uses_qt_gui_services(
                "<mlt><transition><property name=\"mlt_service\" > qtblend </property></transition></mlt>"
            ));
            // Text that merely mentions the property name is not a service.
            assert!(!xml_uses_qt_gui_services(
                "<mlt><property name=\"comment\">mlt_service kdenlivetitle</property></mlt>"
            ));
        }
    }
}
