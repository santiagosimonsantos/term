use term_core::{ModuleRegistry, TokenDecl};

pub const TOKENS: &[TokenDecl] = &[
    TokenDecl {
        name: "widget.card.bg",
        fallback: Some("ui.surface"),
    },
    TokenDecl {
        name: "widget.card.border",
        fallback: Some("ui.border.idle"),
    },
    TokenDecl {
        name: "widget.card.title",
        fallback: Some("ui.muted"),
    },
    TokenDecl {
        name: "widget.stat.value",
        fallback: Some("ui.fg"),
    },
    TokenDecl {
        name: "widget.stat.label",
        fallback: Some("ui.muted"),
    },
    TokenDecl {
        name: "widget.stat.accent",
        fallback: Some("ui.accent"),
    },
    TokenDecl {
        name: "widget.sparkline.line",
        fallback: Some("ui.accent"),
    },
    TokenDecl {
        name: "widget.sparkline.fill",
        fallback: Some("ui.surface"),
    },
    TokenDecl {
        name: "widget.bar.track",
        fallback: Some("ui.bg"),
    },
    TokenDecl {
        name: "widget.bar.fill",
        fallback: Some("ui.accent"),
    },
    TokenDecl {
        name: "widget.bar.label",
        fallback: Some("ui.fg"),
    },
    TokenDecl {
        name: "widget.heatmap.empty",
        fallback: Some("ui.bg"),
    },
    TokenDecl {
        name: "widget.heatmap.low",
        fallback: Some("ui.border.idle"),
    },
    TokenDecl {
        name: "widget.heatmap.mid",
        fallback: Some("agents.state.working"),
    },
    TokenDecl {
        name: "widget.heatmap.high",
        fallback: Some("ui.accent"),
    },
    TokenDecl {
        name: "widget.table.header",
        fallback: Some("ui.muted"),
    },
    TokenDecl {
        name: "widget.table.fg",
        fallback: Some("ui.fg"),
    },
    TokenDecl {
        name: "widget.table.row_alt",
        fallback: Some("ui.surface"),
    },
    TokenDecl {
        name: "widget.table.divider",
        fallback: Some("ui.border.idle"),
    },
    TokenDecl {
        name: "widget.list.fg",
        fallback: Some("ui.fg"),
    },
    TokenDecl {
        name: "widget.list.selected_bg",
        fallback: Some("ui.tab.active"),
    },
    TokenDecl {
        name: "widget.list.selected_fg",
        fallback: Some("ui.tab.active_fg"),
    },
    TokenDecl {
        name: "widget.list.muted",
        fallback: Some("ui.muted"),
    },
    TokenDecl {
        name: "widget.button.bg",
        fallback: Some("ui.tab.idle"),
    },
    TokenDecl {
        name: "widget.button.fg",
        fallback: Some("ui.tab.fg"),
    },
    TokenDecl {
        name: "widget.button.active_bg",
        fallback: Some("ui.tab.active"),
    },
    TokenDecl {
        name: "widget.button.active_fg",
        fallback: Some("ui.tab.active_fg"),
    },
    TokenDecl {
        name: "widget.button.border",
        fallback: Some("ui.border.idle"),
    },
    TokenDecl {
        name: "widget.button.focus",
        fallback: Some("ui.border.focus"),
    },
    TokenDecl {
        name: "widget.badge.bg",
        fallback: Some("ui.surface"),
    },
    TokenDecl {
        name: "widget.badge.fg",
        fallback: Some("ui.fg"),
    },
    TokenDecl {
        name: "widget.badge.border",
        fallback: Some("ui.border.idle"),
    },
    TokenDecl {
        name: "chart.input",
        fallback: Some("ui.muted"),
    },
    TokenDecl {
        name: "chart.output",
        fallback: Some("ui.accent"),
    },
];

pub fn register_tokens(reg: &mut ModuleRegistry<'_>) {
    for decl in TOKENS {
        reg.token(decl.name, decl.fallback);
    }
}
