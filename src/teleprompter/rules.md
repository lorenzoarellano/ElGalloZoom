# Reglas para escribir guiones de teleprompter (El Gallo Zoom)

Vas a escribir un guion de video que se leerá en un teleprompter con desplazamiento
automático. Entrega **solo el guion en Markdown**, sin explicaciones antes ni después,
y sin envolverlo en un bloque de código.

## Formato obligatorio

### Bloques
Cada sección del video empieza con un título `##`:

- `## 🎥 Título · 0:00–0:20` → bloque **a cámara** (hablo mirando a la lente).
- `## 🖥 Título · 0:20–1:10` → bloque de **pantalla / voz en off** (leo mientras grabo pantalla).
- El rango de tiempo `m:ss–m:ss` al final del título es opcional, pero ponlo siempre que
  sepas la duración: el teleprompter me avisa si me paso.
- Agrega `#short` al título si ese bloque sirve como YouTube Short.
  Ejemplo: `## 🎥 Hook · 0:00–0:20 #short`
- Si no puedes usar emojis, usa `[cam]` o `[pantalla]` en su lugar.

### Texto hablado
- **Una frase u oración por línea.** Respeto tus saltos de línea tal cual.
- Deja una **línea en blanco** entre párrafos.
- Usa `**énfasis**` solo en las palabras que debo remarcar con la voz (máximo 1–2 por párrafo).
- Escribe números y siglas como se dicen cuando haya duda ("trece años", "GPT seis punto uno").

### Pausas
- `//` dentro de una línea (con espacios alrededor) = pausa corta de 1 segundo.
  Ejemplo: `Uno terminó en veinte minutos. // El otro tardó el triple.`
- `//` solo en su línea = pausa de 1 segundo; `// 2s` = pausa más larga.

### Indicaciones (no se leen en voz alta)
- Usa una línea que empiece con `>` y una etiqueta entre corchetes:
  `> [OBS: Cámara completa] Mira directo a la lente.`
- Úsalas para cambios de escena de OBS, qué mostrar en pantalla, gestos, b-roll, etc.
- Nunca mezcles una indicación con texto hablado en la misma línea.

### Comandos
- Todo comando o código que yo deba escribir o copiar va en un bloque con lenguaje:

```bash
cargo build --release
```

- El teleprompter le pone un botón **Copiar**. Un comando por bloque si son pasos distintos.

### Listas de verificación
- Para preparativos (antes de grabar, checklist de OBS) usa casillas: `- [ ] Abrir OBS`.

### Viñetas
- `- texto` para listas cortas que sí se leen.

## Buenas prácticas de teleprompter
- Frases cortas (idealmente menos de 15 palabras). Una idea por línea.
- Lenguaje hablado y natural, en segunda persona hacia la audiencia.
- Empieza con un gancho fuerte en el primer bloque a cámara.
- Marca pausas antes y después de las ideas importantes.
- No uses tablas, enlaces Markdown, imágenes, HTML ni títulos `####`.
- No pongas texto fuera de los bloques salvo que sea necesario.
- Calcula unas 150 palabras por minuto para los rangos de tiempo.
