# P-3: Perfil release y tamaño del binario

Medido en Linux (`x86_64`, 20 hilos, `rustc` / `cargo 1.100.0`) sobre `097ed23` con:

- Compilación limpia: `cargo clean --release && timeout 240 cargo build -p term-app -p termctl --release --all-features`
- Tamaño exacto: `stat -c '%n %s' target/release/term target/release/termctl`
- CI: `tools/ci.sh`

Límite de tiempo en release limpia: base `28.85 s` → `+50 %` = `43.28 s`.

## Combinaciones probadas

| Perfil (`[profile.release]`) | `term` (bytes) | `term` (MiB / MB) | `termctl` (bytes) | Release limpia | Δ tiempo | `tools/ci.sh` | Cumple criterio |
|---|---|---|---|---|---|---|---|
| Sin sección (base) | 17 591 544 | 16.78 MiB / 17.59 MB | 645 448 | 28.85 s | — | 7 s | No (> 15 MB) |
| **`strip = true`** | **12 644 248** | **12.06 MiB / 12.64 MB** | **486 200** | **28.46 s** | **-1.4 %** | **8 s** | **Sí (elegida)** |
| `strip = true`, `lto = "thin"` | 12 764 096 | 12.17 MiB / 12.76 MB | 476 576 | 29.62 s | +2.7 % | 8 s | Sí |
| `strip = true`, `codegen-units = 1` | 11 036 248 | 10.52 MiB / 11.04 MB | 470 872 | 43.84 s | +52.0 % | 8 s | No (+52 % > +50 %) |
| `strip = true`, `lto = true`, `codegen-units = 1` | 10 034 136 | 9.57 MiB / 10.03 MB | 419 272 | 90.07 s | +212.2 % | 10 s | No (+212 % > +50 %) |
| `strip = true`, `panic = "abort"` | 10 878 184 | 10.37 MiB / 10.88 MB | 461 536 | 37.90 s | +31.4 % | 9 s | Descartada (`panic = "abort"`) |
| `strip = true`, `lto = "thin"`, `panic = "abort"` | 11 330 704 | 10.81 MiB / 11.33 MB | 461 240 | 25.88 s | -10.3 % | 9 s | Descartada (`panic = "abort"`) |
| `strip = true`, `codegen-units = 1`, `panic = "abort"` | 9 730 688 | 9.28 MiB / 9.73 MB | 466 936 | 37.70 s | +30.7 % | 9 s | Descartada (`panic = "abort"` + `+30.7 %`) |

## Elección

```toml
[profile.release]
strip = true
```

Se elige solo `strip = true` porque deja `target/release/term` en `12 644 248` bytes (`12.06 MiB`, muy por debajo de 15 MB) sin coste de compilación release (`28.46 s`) ni impacto en `tools/ci.sh`; se descarta `panic = "abort"` para que un pánico en el hilo de una PTY no tumbe toda la terminal con todas sus shells, y `codegen-units = 1` por añadir ~30 % de compilación para ~1.5 MiB.
