# term-widgets

Piezas de interfaz sin estado que dibujan en `term_core::Scene` usando tokens de `Theme` y métricas `TextMetrics`.

- `Card`: tarjeta contenedora (`widget.card.bg`, `widget.card.border`, `widget.card.title`).
- `BigNumber`: número grande con etiqueta y delta (`widget.stat.value`, `widget.stat.label`, `widget.stat.accent`).
- `Sparkline`: línea de tendencia normalizada (`widget.sparkline.line`, `widget.sparkline.fill`).
- `BarItem` / `draw_bars`: barras de progreso horizontales (`widget.bar.track`, `widget.bar.fill`, `widget.bar.label`).
- `MiniBars` / `draw_mini_bars`: mini barras verticales compactas para tarjetas KPI.
- `BiDirBars` / `draw_bidir_bars`: barras verticales bidireccionales sobre eje central (`chart.input`, `chart.output`, `widget.card.border`).
- `StackedSegment` / `draw_stacked_bar`: barra horizontal segmentada proporcional (`widget.bar.track` y tokens por segmento).
- `Heatmap`: mapa de calor en rejilla (`widget.heatmap.empty`, `widget.heatmap.low`, `widget.heatmap.mid`, `widget.heatmap.high`).
- `Table`: tabla con cabecera, columnas ponderadas y filas clicables (`widget.table.header`, `widget.table.fg`, `widget.table.row_alt`, `widget.table.divider`).
- `SelectList`: lista seleccionable con insignia opcional y desplazamiento (`widget.list.fg`, `widget.list.selected_bg`, `widget.list.selected_fg`, `widget.list.muted`).
- `Button` / `draw_tab_strip`: botón o pestaña con estado activo y foco (`widget.button.bg`, `widget.button.fg`, `widget.button.active_bg`, `widget.button.active_fg`, `widget.button.border`, `widget.button.focus`).
- `Badge`: insignia compacta tipo píldora (`widget.badge.bg`, `widget.badge.fg`, `widget.badge.border`).
