# Project skills

Project-local AI skills for wide.video, installed with the `skills` CLI
(`npx skills add ... --project`) and tracked in `skills-lock.json` at the repo
root. They are copied into `.agents/skills/` so OpenCode/Freecode and other
supported agents can discover them without global installs.

| Skill | Area | Source | Use it for |
| --- | --- | --- | --- |
| `apple-design` | UI/UX and motion | [emilkowalski/skills](https://github.com/emilkowalski/skills) | Apple-style fluid interaction: interruptible motion, momentum, direct manipulation, reduced motion and design foundations. Apply the principles to Qt; the examples are web-oriented. |
| `improve-animations` | UI/UX and motion | [emilkowalski/skills](https://github.com/emilkowalski/skills) | Read-only motion audit that produces prioritized, self-contained improvement plans. |
| `qt-ui-design` | Qt shell | [TheQtCompanyRnD/agent-skills](https://github.com/TheQtCompanyRnD/agent-skills) | Qt/QML UI design checks and UX audits: DPI, tokens, contrast, hit targets and navigation. Use as audit guidance for the QWidget shell. |
| `qt-cpp-review` | Qt shell | [TheQtCompanyRnD/agent-skills](https://github.com/TheQtCompanyRnD/agent-skills) | Read-only Qt 6 C++ review before commits. Includes deterministic Python lint scripts under `references/lint-scripts/`. |
| `rust-best-practices` | Rust engine | [apollographql/skills](https://github.com/apollographql/skills) | Idiomatic Rust guidance for core/project/host work: ownership, errors, clippy, tests and performance. Follow existing workspace conventions. |
| `macos-design-guidelines` | Desktop UX reference | [ehmo/platform-design-skills](https://github.com/ehmo/platform-design-skills) | Apple HIG reference for desktop layout, menus, keyboard control and window structure. SwiftUI/AppKit examples; borrow the UX rules, not the macOS APIs. |
| `ui-ux-pro-max` | UI/UX design database | [nextlevelbuilder/ui-ux-pro-max-skill](https://github.com/nextlevelbuilder/ui-ux-pro-max-skill) | Searchable styles, palettes, typography, UX guidelines and accessibility rules with helper scripts under `scripts/`. Web/mobile-leaning; less Qt-specific. |
| `video-edit` | Video/FFmpeg | [OpenMontageInc/OpenMontage](https://github.com/OpenMontageInc/OpenMontage) | FFmpeg/ffprobe recipes for trim, concat, resize, audio, compress and convert. Standalone CLI focus; not wired to the MLT/Rust engine. |

The last three are optional additions on top of the five core skills.

## Managing

- List installed skills: `npx skills list`
- Check for updates: `npx skills check`
- Update project skills: `npx skills update`
- Restore from the lock file: `npx skills install`

Do not add these skills to `.gitignore`; the lock file pins each source commit
so a fresh checkout can restore the same set.
