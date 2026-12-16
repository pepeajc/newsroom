# Mejoras del panel HTML (dashboard)

_Last updated: 2026-12-16_

## Análisis del estado actual

### Qué muestra el dashboard hoy

El panel (`src/web/index.html` servido por `src/serve.rs`) tiene tres bloques:

1. **Resumen** — estado del timer systemd, schedule, próxima ejecución, última corrida, backup KB, backend LLM.
2. **Controles** — botones para instalar/activar/desactivar el timer, ejecutar ahora, detener.
3. **Por área** — las 7 etapas del pipeline con los modelos que usan cada una; contadores de artículos por estado (`new`, `evaluated`, `approved`, `written`, …); contadores de drafts por verificación; y una lista de días con los archivos "ready" (solo título y nombre de archivo).

### Qué NO muestra

| Gap | Impacto |
|---|---|
| Progreso en tiempo real del pipeline en ejecución | No se sabe en qué etapa está ni cuánto lleva |
| Contenido de los drafts | No se puede aprobar/rechazar desde el panel; hay que abrir los .md a mano |
| Reportes de verificación | No hay visibilidad de qué falló ni qué pasó |
| Fact sheets | No se ven los hechos que se usaron para escribir |
| URLs de fuentes originales | Solo están en el front matter del .md |
| Multimedia (imágenes, vídeos, posts) | El extractor descarta todo lo que no es texto |
| Historial de corridas anteriores | Solo el log de las últimas 40 líneas |

---

## Mejoras propuestas

### Prioridad 1 — Flujo de trabajo visible y aprobación

#### 1A. Vista de pipeline en ejecución

**Qué:** Cuando hay una corrida activa, mostrar un panel temporal con:
- Etapa actual resaltada (las completadas en verde, la actual con spinner, las pendientes en gris).
- Contador de items procesados/pendientes por etapa (ej: "fetch: 42/59", "evaluate: 12/42").
- Tiempo transcurrido y estimado.
- Mini-log en vivo de las últimas 10 líneas del stage actual.

**Cómo:**
- El endpoint `/api/status` ya devuelve el estado del servicio; ampliar con `pipeline_progress` si el servicio está `active`.
- `pipeline.rs` ya lleva `StageResult`; exponer progreso vía un archivo temporal `data/pipeline-progress.json` que el serve lee.
- El HTML hace polling cada 5s durante una corrida.

**Esfuerzo:** Mediano. Requiere que `pipeline.rs` escriba progreso incremental.

#### 1B. Panel de aprobación de drafts

**Qué:** Una sección con los drafts pendientes de revisar (`needs_review` y `verified` sin publicar), mostrados como tarjetas con:
- Título, writer, estado de verificación (badge verde/amarillo).
- El contenido del draft renderizado (Markdown → HTML).
- La fact sheet como lista de hechos con su evidencia.
- URLs de las fuentes originales (clicables).
- El reporte de verificación (colapsable).
- Botones: **"Aprobar"** (mueve a `ready/`), **"Rechazar"**, **"Reescribir"** (dispara verify --story de nuevo).

**Cómo:**
- Nuevo endpoint: `GET /api/drafts?area=nba&status=verified|needs_review|pending`.
- Nuevo endpoint: `POST /api/drafts/<id>/approve` (copia a ready/).
- El serve lee los .md de `output/<area>/` y los reportes `.report.md`.
- Renderizar Markdown en el cliente (librería ligera embebida, sin CDN por CSP).

**Esfuerzo:** Alto. Es la pieza más grande. Pero es la que da más valor al usuario.

#### 1C. Historial de corridas

**Qué:** Una tabla con las últimas N corridas (fecha, duración, artículos/drafts/ready por área, errores).

**Cómo:** Parsear `journalctl --user -u newsroom.service` o guardar un `data/runs.jsonl` al terminar cada `run`.

---

### Prioridad 2 — Multimedia en los drafts

Esto requiere cambios en el extractor y en cómo se almacenan/presentan los drafts.

#### 2A. Extracción de multimedia durante el fetch del body

**Qué:** Cuando `fetch_body()` descarga un artículo, extraer además del texto:
- **Imágenes:** URLs de `<img>` con `alt` text, `og:image`, `twitter:image`. No descargar.
- **Vídeos de YouTube:** iframes de `youtube.com/embed/...` o enlaces a `youtube.com/watch?v=...`.
- **Posts de X/Twitter:** `blockquote.twitter-tweet` o enlaces a `x.com/*/status/*` (con `data-tweet-id` para embeds).
- **Otros embeds:** Instagram, TikTok (ya se descartan; considerar capturar la URL al menos).

**Cómo:**
- Nueva struct `MediaItem { kind, url, caption, thumbnail_url? }` en `fetcher/extract.rs`.
- `Extracted` pasa a tener `pub media: Vec<MediaItem>`.
- Las imágenes relevantes son las que NO están dentro de los elementos `STRIP` (evitar ads, nav, etc.).
- Los vídeos YouTube se detectan por patrón de URL en `<a href>` e iframes.
- Los tweets se detectan por `blockquote.twitter-tweet` (ahora se descartan: cambiar a "capturar URL y descartar el contenido").

#### 2B. Almacenamiento de multimedia en la DB

**Qué:** Nueva tabla `article_media`:
```sql
CREATE TABLE article_media (
  id INTEGER PRIMARY KEY,
  article_id INTEGER REFERENCES articles(id),
  kind TEXT NOT NULL,         -- 'image', 'youtube', 'tweet', 'other'
  url TEXT NOT NULL,
  caption TEXT,
  thumbnail_url TEXT,
  created_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
);
```

Alternativa más simple: guardar como JSON en una columna `media` de `articles`.

#### 2C. Multimedia en el front matter de los drafts

**Qué:** El writer añade al front matter:
```yaml
media:
  - kind: image
    url: "https://..."
    caption: "Tatum celebra la victoria en la NBA Cup"
  - kind: youtube
    url: "https://www.youtube.com/watch?v=..."
  - kind: tweet
    url: "https://x.com/ESPNNBA/status/..."
```

**Cómo:** La fact sheet ya viaja al writer; pasar también `media`. El writer (prompt) incluye las URLs en el front matter. O mejor: hacerlo determinístico en `writer.rs` (inyectar el front matter de media después de la generación LLM).

#### 2D. Renderizado de multimedia en el dashboard

**Qué:** En el panel de aprobación (1B), cada draft muestra:
- Imágenes como `<img>` con lazy loading.
- YouTube como iframe embed.
- Tweets como blockquote embebido (o screenshot via API de X, pero eso es externo).
- Enlace a la fuente original siempre visible.

---

### Prioridad 3 — Proceso abierto de trabajo

#### 3A. Vista de "storia" (no solo artículo)

**Qué:** El dashboard agrupa por story (no por artículo individual):
- Cada story muestra: título de referencia, artículos asociados (source + title + URL), stage actual, evaluación del editor, fact sheet, drafts, verificación.
- Se puede hacer clic para expandir cada historia y ver todo su recorrido.

**Cómo:**
- La DB ya tiene `stories` + `articles` (FK) + `evaluations` + `fact_sheets` + `drafts`.
- Nuevo endpoint: `GET /api/stories?area=nba&stage=all|pending|approved|written|verified`.
- Vista en el HTML tipo kanban o timeline.

#### 3B. Timeline visual del pipeline

**Qué:** Un diagrama de flujo interactivo donde cada historia se mueve de etapa en etapa. Las etapas se muestran como columnas (kanban) o como nodos conectados.

---

## Implementación sugerida (fases)

### Fase A — Valor rápido (1-2 días)

1. **Endpoint `/api/drafts`** que lista los drafts con su contenido.
2. **Sección "Approval queue"** en el dashboard que renderiza los drafts como tarjetas con:
   - Título, writer, badge de verificación.
   - Cuerpo del draft (Markdown → HTML básico).
   - URLs de fuentes (desde el front matter).
   - Reporte de verificación colapsable.
   - Fact sheet como lista.
3. **Botón "Approve"** que mueve el draft a `ready/`.

No requiere tocar el extractor ni la DB. Solo sirve los archivos de `output/` que ya existen.

### Fase B — Multimedia (2-3 días)

1. Modificar `fetcher/extract.rs` para extraer imágenes, vídeos y tweets.
2. Nueva columna `media` en `articles` (JSON) o tabla `article_media`.
3. Pasar `media` al writer para que lo incluya en el front matter (o inyección determinística).
4. Renderizar multimedia en el panel de aprobación.

### Fase C — Pipeline en vivo (1 día)

1. `pipeline.rs` escribe `data/pipeline-progress.json` en cada stage.
2. El dashboard lo muestra como barra de progreso por etapa.

### Fase D — Vista por story (2-3 días)

1. Endpoint `/api/stories` con datos completos de cada historia.
2. Vista kanban o timeline en el HTML.

---

## Consideraciones técnicas

### CSP (Content Security Policy)

El CSP actual es `default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'`. Para renderizar imágenes externas, iframes de YouTube o embeds de X, hay que ampliar:
- `img-src https: data:` (imágenes de fuentes externas).
- `frame-src https://www.youtube.com https://platform.twitter.com` (embeds).
- NO cambiar `script-src` (los embeds de tweet de X necesitan scripts → usar un `<blockquote>` estático con link, o un screenshot).

### Markdown rendering

Sin CDN (por CSP). Opciones:
- Markdown a HTML en Rust (serve.rs) antes de enviarlo (crate `pulldown-cmark`, ya disponible como transitive dep de `scraper`? No, independiente). Añadir `pulldown-cmark` como dep.
- O un renderer mínimo en JS inline (~100 líneas para los casos que usamos: #, ##, **, _, -, >, links).

### Peso del extractor

Añadir extracción de multimedia al extractor no debe ralentizar el fetch. Las imágenes y vídeos se detectan en el HTML ya descargado (sin requests adicionales). Solo se guardan URLs.

### Posts de X (Twitter)

- La API de X requiere autenticación → descartada.
- Alternativa: extraer la URL del tweet y mostrar un enlace. El usuario puede hacer clic y verlo.
- Si el tweet tiene imagen/vídeo y está embebido en el artículo, a veces hay una `<meta property="og:image">` con el thumbnail.
- Para el embed completo necesitaríamos el oEmbed API de X (`publish.twitter.com/oembed?url=...`) que no requiere auth pero sí una request extra.

### Videos de YouTube

- Detectar iframes `youtube.com/embed/<ID>` → extraer el video ID.
- En el dashboard, renderizar como iframe embed (necesita `frame-src` en CSP).
- Alternativa ligera: thumbnail + link (sin iframe, sin ampliar CSP).

---

## Resumen de prioridades

| # | Mejora | Valor | Esfuerzo | Depende de |
|---|---|---|---|---|
| 1B | Panel de aprobación con contenido | **Alto** | Alto | Nada |
| 3A | Vista por story (kanban) | **Alto** | Medio | Nada |
| 1A | Pipeline en ejecución con progreso | Medio | Medio | pipeline.rs |
| 2A-D | Multimedia (imágenes, vídeos, tweets) | **Alto** | Alto | Extractor + DB + writer |
| 1C | Historial de corridas | Medio | Bajo | journalctl o runs.jsonl |

**Recomendación:** empezar por 1B (panel de aprobación) + 1C (historial), porque da valor inmediato sin tocar el pipeline. Luego multimedia (2A-D) y pipeline en vivo (1A).
