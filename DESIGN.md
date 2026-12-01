# Terminal interface design

The definitive TUI design is **not approved or implemented**. Phase 0 exposes only a CLI. This avoids a static dashboard pretending to manage unavailable services.

Planned UI boundary: a Ratatui/Crossterm frontend owns rendering, focus/navigation, modal state and terminal cleanup, consuming the same typed core services as the CLI. Network/download/launch work must use bounded background tasks and events rather than block rendering. Redraw only on changed state, input or resize, not permanent polling. Platform information must say unavailable when absent.

Preserve all main and instance sections, customizable keybindings and visual/accessibility requirements from `AGENTS.md` section 7, tracked individually in `FEATURES.md`. Start with discreet borders, consistent spacing, a clear hierarchy and minimal animation. Provide 16-color/256-color/true-color policies, `NO_COLOR`, Unicode/ASCII fallback, small-terminal layouts and keyboard-complete access. Mouse support stays optional.

Before freezing a visual design, show a real interactive proposal for user review. Before calling it implemented, test normal/error/panic/interceptable-signal restoration, full keyboard navigation, resize, scrolling/search, modals and noninteractive/unsupported-terminal behavior. No browser/web framework, Electron or WebView is planned.
