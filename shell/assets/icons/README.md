# Shell icons

The desktop shell ships its icons as small outline SVGs compiled into the
`widevideo-shell` executable (see `shell/resources.qrc`, prefix `/icons`). There
is no icon font, no network access at runtime and no raster icon theme to
install.

## Source and licence

Most icons come from [Lucide](https://lucide.dev/) Static v0.468.0, which is
released under the ISC licence. A copy of that licence is included next to this
file as `LICENSE-lucide.txt`, and every Lucide SVG keeps its
`@license lucide-static v0.468.0 - ISC` header comment. wide.video itself stays
GPL-3.0-or-later; the Lucide icons remain under ISC.

## Conventions

- One icon per file, named in kebab-case: `shell/assets/icons/<name>.svg`.
- Draw on a 24x24 viewBox with `fill="none"`, `stroke="currentColor"`,
  `stroke-width="2"`, `stroke-linecap="round"` and `stroke-linejoin="round"`.
  The icon engine replaces `currentColor` with the active theme colour at paint
  time; do not bake in a fixed colour unless an icon is a custom exception.
- Keep strokes inside roughly 2px of the viewBox edge so the icon reads well at
  16, 20 and 24 px and at 100-200% display scaling.
- Add the SVG under `shell/assets/icons/`, regenerate `shell/resources.qrc` (or
  add the matching `<file alias="...">` entry by hand) and use the base name
  through `Icons::icon("name")`. Do not reference the resource path directly
  from widgets.
- Custom icons that are not from Lucide must state their origin in this file
  and, when applicable, their licence.

## Current set

Bundled search/transport, file, editing, panel, status and launcher icons
(`play`, `pause`, `clapperboard`, `folder-open`, `trash-2`, `triangle-alert`,
`sun-moon`, ...). `Icons::names()` and `Icons::count()` report what was
compiled into the current build.
