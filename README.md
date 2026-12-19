<p align="center">
  <img src=".icons/logo-buena-carajo-icono.png" alt="Convertir Todo" width="96" height="96" />
</p>

<h1 align="center">Convertir Todo</h1>

<p align="center">
  <strong>Conversor local de documentos de alta precisión y llenador exacto de formularios PDF (0 mm de desfase) construido en Rust.</strong>
</p>

<p align="center">
  <img alt="Rust" src="https://img.shields.io/badge/Rust-edition%202024-orange?logo=rust" />
  <img alt="Axum" src="https://img.shields.io/badge/Server-Axum%20%2B%20Tokio-1d4ed8" />
  <img alt="Localhost" src="https://img.shields.io/badge/Network-127.0.0.1%20only-16a34a" />
  <img alt="License" src="https://img.shields.io/badge/License-GPLv3-blue" />
</p>

---

**Convertir Todo** es un servicio `localhost` siempre activo, 100 % privado (ningún archivo sale de tu equipo) y determinístico. Combina una interfaz web ligera (HTML5 + CSS + JS vanilla embebidos en el binario) con dos pipelines independientes en Rust:

1. **Conversión entre formatos (IR Canónica Hub-and-Spoke)**
   `Lector → IR Canónica → Normalización → Escritor` para **Markdown**, **TXT estructurado (tipo docs)**, **TXT plano**, **PDF**, **DOCX**, **HTML**, **ODT** y **RTF**.
2. **Completado exacto de PDFs in-place (0 mm de desfase)**
   Modifica formularios **AcroForm** directamente sobre el PDF original con `lopdf` o estampa texto UTF-8 / tildes (`✓` / `✗`) en coordenadas exactas `(x, y)` sobre PDFs planos sin remaquetar ni desplazar las páginas originales.

---

## Matriz de formatos

| Formato | ID | Lectura | Escritura | Motor principal | Herramienta externa |
| :--- | :--- | :---: | :---: | :--- | :--- |
| **Markdown (GFM)** | `md` | ✅ | ✅ | `pulldown-cmark` | Ninguna |
| **TXT estructurado (docs)** | `txt_docs` | ✅ | ✅ | Nativo Rust (80 col., tablas ASCII, títulos subrayados) | Ninguna |
| **TXT plano (raw)** | `txt_raw` | ✅ | ✅ | Nativo Rust (`encoding_rs` + `chardetng` + NFC) | Ninguna |
| **PDF** | `pdf` | ✅ | ✅ | **Lectura:** PDFium (`pdfium-render`) + OCR opcional<br>**Escritura:** Typst embebido (`0.15`) | `libpdfium` / `pdfium.dll` (lectura y vistas previas); `tesseract` opcional (OCR) |
| **DOCX (Word / Google Docs)** | `docx` | ✅ | ✅ | `docx-rs` nativo (y Pandoc para OMML matemático) | `pandoc` opcional (ecuaciones OMML nativas) |
| **HTML5** | `html` | ✅ | ✅ | `scraper` + `ammonia` (sanitización XSS) | Ninguna |
| **ODT (OpenDocument)** | `odt` | ✅ | ✅ | Puente aislado Pandoc / LibreOffice | `pandoc` o `libreoffice` |
| **RTF** | `rtf` | ✅ | ✅ | Puente aislado Pandoc / LibreOffice | `pandoc` o `libreoffice` |

---

## Características destacadas

- **Tablas DOCX listas para Google Docs, Word y LibreOffice:** anchos de columna proporcionales al contenido (evita columnas aplastadas), bordes visibles (`0,75 pt`), encabezado sombreado, zebra suave, padding interno, `cantSplit` y tipografía Arial limpia.
- **Soporte matemático completo:** detecta bloques `$$...$$`, `\[...\]`, `\begin{equation}`, inline `$...$`, `\(...\)`, unidades LaTeX (`220\text{ V}`, `0{,}23\text{ A}`) y subíndices (`W_p`, `I_s`, `R_{carga}`), preservando identificadores `snake_case` y bloques de código. Exporta a ecuaciones nativas OMML en DOCX (vía Pandoc), matemática nativa en Typst PDF, HTML y Unicode limpio en `txt_docs`.
- **Pegado inteligente desde Google Docs / NotebookLM / web:** al pegar en la caja de texto, convierte tablas HTML y fórmulas KaTeX del portapapeles en Markdown GFM sin perder columnas.
- **Extracción PDF de alta fidelidad:** reconstruye orden de lectura en múltiples columnas mediante bounding boxes, re-une palabras cortadas por guion, filtra encabezados/pies repetidos y activa OCR (`tesseract` `spa+eng`) en páginas escaneadas.
- **Completado de PDFs in-place + plantillas JSON:** vista previa PNG página a página, clic para posicionar campos, ajuste fino por puntos (`±1 pt`), aplanado opcional de AcroForm y guardado de plantillas JSON reutilizables.
- **Nombre de archivo personalizable:** panel dedicado en ambas pestañas para elegir el nombre del documento de salida con extensión automática.
- **Seguridad local por defecto:** bind estricto a `127.0.0.1:7878`, detección por magic bytes (`infer`), límites de carga (`32 MiB`) y protección contra zip-bombs y path traversal, subprocesos aislados sin shell y con timeout de 30 s, y cabeceras CSP/nosniff/no-referrer.

---

## Instalación en Linux (rama `main`)

### 1. Requisitos
- **Rust** estable (`rustup` con toolchain 1.85+ / edición 2024).
- **PDFium** (`libpdfium.so`, para lectura de PDFs y vistas previas):
  ```bash
  mkdir -p ~/.local/lib/pdfium
  curl -fsSL https://github.com/bblanchon/pdfium-binaries/releases/latest/download/pdfium-linux-x64.tgz \
    | tar -xz -C ~/.local/lib/pdfium
  ```
- **Opcionales recomendados** (Ubuntu / Debian):
  ```bash
  sudo apt update && sudo apt install -y pandoc tesseract-ocr tesseract-ocr-spa
  ```

### 2. Compilar y ejecutar
```bash
git clone https://github.com/EihtSlowFlow/Convertir-Todo.git
cd Convertir-Todo
cargo build --release
```

Ejecución directa:
```bash
PDFIUM_LIB_DIR="$HOME/.local/lib/pdfium/lib" ./target/release/text-converter
```

Abrí `http://127.0.0.1:7878` en tu navegador.

### 3. Servicio siempre activo (`systemd --user`) y dominio local
```bash
mkdir -p ~/.local/bin ~/.config/systemd/user
cp target/release/text-converter ~/.local/bin/text-converter
cp docs/deploy/text-converter.service ~/.config/systemd/user/text-converter.service
# Ajustá las rutas de usuario en ~/.config/systemd/user/text-converter.service si tu usuario no es `ramiro`
systemctl --user daemon-reload
systemctl --user enable --now text-converter.service
```

Alias local opcional (`http://convertidor-formatos:7878`):
```bash
grep -qE '(^|[[:space:]])convertidor-formatos([[:space:]]|$)' /etc/hosts \
  || printf '127.0.0.1  convertidor-formatos\n' | sudo tee -a /etc/hosts
```

*(Para liberar espacio en disco tras instalar el binario en `~/.local/bin/text-converter`, podés ejecutar `cargo clean`.)*

---

## Instalación en Windows (rama `windows`)

La rama **`windows`** incluye soporte nativo refinado para Windows (resolución automática de `pdfium.dll` junto al `.exe`, supresión de ventanas de consola `CREATE_NO_WINDOW` al ejecutar `pandoc`/`tesseract`, aislamiento de `USERPROFILE`/`APPDATA`, rutas `file:///` de LibreOffice, almacenamiento por defecto en `%LOCALAPPDATA%\text-converter\templates` y scripts de instalación en PowerShell).

### 1. Requisitos
- **Rust** para Windows (`rustup` + *Visual Studio C++ Build Tools*).
- **Opcionales recomendados** (vía `winget`):
  ```powershell
  winget install JohnMacFarlane.Pandoc
  winget install UB-Mannheim.TesseractOCR
  ```
  *(En el instalador de Tesseract, marcá el idioma **Spanish** para OCR en español).*

### 2. Clonar la rama `windows` e instalar automáticamente
```powershell
git clone -b windows https://github.com/EihtSlowFlow/Convertir-Todo.git
cd Convertir-Todo
powershell -ExecutionPolicy Bypass -File .\docs\deploy\windows\setup-windows.ps1
```

El script realiza todo el proceso de forma local:
1. Descarga `pdfium-win-x64.tgz` y extrae `pdfium.dll` junto a `text-converter.exe` en `%LOCALAPPDATA%\text-converter\`.
2. Compila `cargo build --release` y copia el binario.
3. Registra una tarea programada (*Task Scheduler*) para arrancar oculto al iniciar sesión en `http://127.0.0.1:7878`.

*(Para desinstalar la tarea y el binario: `.\docs\deploy\windows\uninstall-windows.ps1`.)*

### 3. Alias local opcional en Windows (`http://convertidor-formatos:7878`)
En PowerShell **como Administrador**:
```powershell
Add-Content -Path "$env:SystemRoot\System32\drivers\etc\hosts" -Value "`r`n127.0.0.1  convertidor-formatos"
```

---

## API HTTP local

| Método | Ruta | Descripción |
| :--- | :--- | :--- |
| `GET` | `/` | Interfaz web local (dos pestañas: *Convertir Formatos* y *Completar PDF Exacto*) |
| `GET` | `/api/health` | Estado del servicio (`200 OK`) |
| `GET` | `/api/formats` | Matriz dinámica de formatos y disponibilidad de herramientas externas |
| `POST` | `/api/convert` | Conversión `multipart/form-data` (`file` o `text`, `source_format`, `target_format`, `max_width`, `link_style`, `line_ending`, `profile`, `ocr`, `response_mode`) |
| `POST` | `/api/pdf-forms/inspect` | Inspecciona campos AcroForm y genera vistas previas PNG vía PDFium |
| `POST` | `/api/pdf-forms/fill` | Completa AcroForm in-place y/o estampa overlays `(x, y)` con fuente UTF-8 embebida |
| `GET` / `POST` | `/api/pdf-forms/templates` | Lista o guarda plantillas JSON de coordenadas reutilizables |
| `GET` / `DELETE` | `/api/pdf-forms/templates/{id}` | Obtiene o elimina una plantilla guardada |

### Variables de entorno

| Variable | Valor por defecto | Descripción |
| :--- | :--- | :--- |
| `HOST` | `127.0.0.1` | Dirección de escucha (mantener loopback local salvo necesidad explícita) |
| `PORT` | `7878` | Puerto HTTP local |
| `PDFIUM_LIB_DIR` | *(autodetectado)* | Carpeta que contiene `libpdfium.so` (Linux) o `pdfium.dll` (Windows) |
| `FORM_TEMPLATES_DIR` | `data/form-templates` *(Linux)* / `%LOCALAPPDATA%\text-converter\templates` *(Windows)* | Directorio donde se guardan las plantillas JSON |
| `MAX_UPLOAD_BYTES` | `33554432` (32 MiB) | Tamaño máximo de archivo subido por petición |
| `RUST_LOG` | `info` | Nivel de logs (`tracing`) |

---

## Estructura del proyecto

```text
├── src/
│   ├── ir/             # IR canónica, detección de encoding/NFC, matemática LaTeX y normalización
│   ├── pipeline/       # FormatRegistry, traits Reader/Writer y detección en 3 niveles
│   ├── readers/        # Lectores: md, txt, pdf (PDFium + OCR), html, docx, odt/rtf
│   ├── writers/        # Escritores: md, txt_docs, txt_raw, typst_pdf, html, docx, odt/rtf
│   ├── pdf_forms/      # Pipeline 2: llenado PDF in-place, Type0 UTF-8 y plantillas JSON
│   ├── bridges/        # Ejecución aislada con timeout para pandoc / libreoffice
│   ├── server/         # Router Axum, cabeceras de seguridad y endpoints HTTP
│   ├── pdfium_runtime.rs
│   └── security.rs     # Magic bytes (infer), anti zip-bomb y path traversal
├── static/             # UI web vanilla embebida (HTML5, tokens.css, styles.css, app.js, paste_md.js)
├── assets/fonts/       # Fuentes DejaVuSans UTF-8 empaquetadas
├── .icons/             # Favicons e ícono de marca embebidos
├── docs/deploy/        # Unidad systemd (Linux) y scripts PowerShell (rama windows)
└── tests/              # Suite de integración y fixtures en español
```

---

## Desarrollo y pruebas

```bash
cargo clippy --all-targets -- -D warnings
cargo test
```

## Licencia

Distribuido bajo licencia **GPL-3.0-or-later**. Consultá [LICENSE](LICENSE) para más detalles.
