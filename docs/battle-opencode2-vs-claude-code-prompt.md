# Batalla de Agentes: OpenCode 2 vs Claude Code (ELGalloZoom)

Documentación de referencia de la batalla grabada sobre código en producción de **ELGalloZoom** (partiendo del commit `c2f9507` de `main`), enfrentando a **OpenCode 2** y **Claude Code** bajo condiciones controladas e idénticas.

## Condiciones de la batalla

- **Modelo:** `claude-sonnet-5-5` (esfuerzo `medium`) directo contra la API oficial de Anthropic.
- **Presupuesto y llaves:** cuenta prepago de `$15.00 USD` con dos API keys separadas (`OpenCode2` y `Claude-code`).
- **Configuración limpia:** instalaciones puras sin plugins, sin MCPs y sin memoria persistente (`Claude Code` ejecutado con `--bare` y `--strict-mcp-config`).
- **Aislamiento Git:** dos clones independientes del commit `c2f9507` sin remoto configurado.

---

## Prompt exacto de la batalla

```markdown
Implementa una nueva funcionalidad nativa para macOS en ELGalloZoom: un censurador automático de API keys y secretos en vivo sobre la pantalla, 100% local (sin llamadas a internet ni APIs externas).

Contexto del proyecto:
- Sigue exactamente los patrones existentes del repositorio (módulo dedicado como src/timer/ + pestaña propia en src/ui.rs + persistencia con #[serde(default)] en src/config.rs + helpers de macOS en src/mackit.rs y frameworks en build.rs).
- No rompas ninguna funcionalidad existente (Zoom 120 FPS, Spotlight, Keycast, Teleprompter ni Timer) ni la compilación condicional para Windows.

Requisitos funcionales:
1. Captura y OCR local en macOS:
   - Usa Apple Vision (VNRecognizeTextRequest) en segundo plano para detectar texto en pantalla de forma periódica (intervalo configurable entre 150 ms y 1000 ms, default 250 ms) sin bloquear el hilo de zoom ni la UI.
   - Verifica el permiso de Grabación de Pantalla de macOS y muestra el estado claramente en la UI (con botón para solicitarlo o abrir Configuración del Sistema si falta).
   - Evita el parpadeo: la captura que alimenta al OCR debe excluir la propia ventana del overlay de censura para leer siempre lo que está debajo, mientras grabadores como OBS sí capturan el overlay de censura encima.
2. Detección de secretos (con pruebas unitarias en Rust):
   - Detecta patrones reales de API keys y tokens: Anthropic (sk-ant-), OpenAI (sk-proj- y sk-), GitHub (ghp_, github_pat_), AWS (AKIA...), Stripe (sk_live_, pk_live_), Google (AIza...), JWT (eyJ...) y valores asignados a variables comunes (.env: API_KEY=, SECRET=, TOKEN=, PASSWORD=).
   - Permite añadir patrones o palabras personalizadas desde la UI (por ejemplo correos o dominios privados).
   - Incluye pruebas unitarias (cargo test) cubriendo positivos, falsos positivos y el mapeo de coordenadas normalizadas de Vision (origen abajo-izquierda) a coordenadas de pantalla macOS.
3. Overlay de censura en vivo:
   - Dibuja rectángulos click-through (no interceptan clics ni teclado) sobre cada secreto detectado con un pequeño margen de seguridad.
   - Estilo configurable desde la UI: caja negra sólida con etiqueta "OCULTO" o difuminado/oscurecido estilo Capibara (reutilizando src/mackit.rs).
   - Atajo global de teclado para activar/desactivar al instante (compatible con src/hook.rs) y toggle en la nueva pestaña de Settings y/o menú tray.
   - Respeta pantallas Retina/HiDPI y multi-monitor; al desactivar o cerrar la app limpia todos los overlays de inmediato.

Entregables y verificación obligatoria:
- cargo test pasando al 100%.
- cargo build --release compilando sin errores en macOS (y cargo check sin romper código compartido).
- Resumen breve de los archivos tocados y cómo probarlo en vivo.
```

---

## Resultados oficiales de la batalla (Anthropic Console)

| Métrica | OpenCode 2 (`batalla/opencode`) | Claude Code (`batalla/claude-code`) |
|---|---|---|
| **Tiempo total** | `15:56` | `17:56` en cronómetro en vivo (`16:56` narrado en video) |
| **Costo oficial API Anthropic** | `$1.05 USD` | `$1.47 USD` (`+$0.42` / `+40%`) |
| **Tokens totales (`claude-sonnet-5-5`)** | `1,742,239` | `2,256,830` (`+29.5%`) |
| **Líneas agregadas** | `+1,722` (11 archivos) | `+2,179` (12 archivos) |
| **Pruebas agregadas** | `20` unitarias | `26` (incluye prueba E2E con Apple Vision) |
| **Motor de captura macOS** | Core Graphics + hash de píxeles | `ScreenCaptureKit` + fallback por `dlsym` + `QOS_CLASS_UTILITY` |

---

## Por qué se integró esta rama en `main`

- **Captura moderna con respaldo:** utiliza `ScreenCaptureKit` para excluir nativamente el overlay del propio proceso y mantener compatibilidad mediante fallback dinámico (`dlsym`), ejecutando el trabajo de OCR en segundo plano con `QOS_CLASS_UTILITY`.
- **Arquitectura modular:** separa de forma limpia el ciclo de ventana/captura (`src/censor/mac.rs`), la inferencia con Apple Vision (`src/censor/ocr.rs`), el detector de patrones (`src/censor/detect.rs`) y el mapeo de coordenadas (`src/censor/geom.rs`).
- **Cobertura adicional:** incorpora detección de tokens `Bearer` y una prueba de extremo a extremo que pasa texto real a través de Apple Vision.
