// Nomus download page: picks the package for the visitor's system from the latest
// GitHub release and translates the page (English / Spanish).
(() => {
  "use strict";

  const REPO = "devMathiuX/Nomus";
  const API = `https://api.github.com/repos/${REPO}/releases/latest`;
  const FALLBACK = `https://github.com/${REPO}/releases/latest`;

  const ES = {
    "nav.features": "Funciones",
    "nav.download": "Descargar",
    "hero.title": "Orden a partir del ruido.",
    "hero.lede": "Una app rápida y enfocada para hacer beats y producir música. Secuenciador por pasos, piano roll, playlist, mezclador y plugins VST3/CLAP en una descarga pequeña que abre en menos de un segundo.",
    "cta.generic": "Descargar Nomus",
    "cta.free": "Gratis y de código abierto",
    "f.rack.t": "Channel Rack",
    "f.rack.d": "Programá beats en una grilla de pasos con velocity por paso, gráfico de velocity, swing y variaciones de patrón.",
    "f.piano.t": "Piano Roll",
    "f.piano.d": "Dibujá, mové y cuantizá notas con carril de velocity. La vista sigue al cursor mientras suena la canción.",
    "f.playlist.t": "Herramientas de Playlist",
    "f.playlist.d": "Herramientas Dibujar, Seleccionar, Cortar, Silenciar y Borrar con ajuste a compás, tiempo o paso, más mute, solo y armado de grabación por pista.",
    "f.clips.t": "Edición de clips",
    "f.clips.d": "Cortá clips en dos, recortá cualquier borde, arrastrá los fundidos de entrada y salida, ajustá la ganancia en dB y silenciá clips sueltos.",
    "f.rec.t": "Grabación",
    "f.rec.d": "Grabá el micrófono desde el marcador de la canción, con cuenta previa. La toma se dibuja en vivo y queda como clip de audio.",
    "f.mixer.t": "Mezclador",
    "f.mixer.d": "16 inserts con EQ, compresor, delay y reverb, buses de envío, sidechain en el compresor y limitador en el master.",
    "f.plugins.t": "Plugins VST3 y CLAP",
    "f.plugins.d": "Cargá instrumentos y efectos VST3 y CLAP, abrí sus editores, automatizá sus parámetros y guardá su estado en el proyecto.",
    "f.auto.t": "Automatización y MIDI",
    "f.auto.d": "Clips de automatización para volumen, paneo y parámetros de plugins. Importá y exportá archivos MIDI, y exportá WAV, FLAC o stems.",
    "f.light.t": "Liviano y en tu idioma",
    "f.light.d": "Un solo binario nativo escrito en Rust que en reposo usa casi 0% de CPU. En español o inglés, y se actualiza solo.",
    "g.piano": "Piano Roll: acordes, carril de velocity y cuantizado.",
    "g.mixer": "Mezclador: efectos por insert, envíos y sidechain.",
    "g.clips": "Edición de clips con la interfaz en español: ganancia y fundidos del clip seleccionado.",
    "dl.title": "Descargar",
    "dl.latest": "Última versión:",
    "dl.win": "Windows 10 o posterior, 64 bits. El instalador no pide permisos de administrador; el .zip funciona sin instalar.",
    "dl.mac": "Apple silicon e Intel. Abrí la imagen de disco y arrastrá Nomus a Aplicaciones.",
    "dl.linux": "x86_64. El AppImage funciona en la mayoría de las distribuciones y se actualiza solo.",
    "dl.notes": "Builds sin firmar: en macOS, la primera vez hacé clic derecho en Nomus y elegí Abrir; en Windows, elegí Más información y luego Ejecutar de todas formas.",
    "dl.all": "Todas las versiones y checksums",
    "foot": "Nomus es software libre bajo la GNU GPL v3.0 o posterior.",
    "foot.src": "Código fuente",
    "for": "Descargar para",
    "here": "tu sistema",
  };
  const EN = { for: "Download for", here: "your system" };
  const OS_NAMES = { windows: "Windows", macos: "macOS", linux: "Linux" };

  const $ = (sel) => document.querySelector(sel);
  const $$ = (sel) => Array.from(document.querySelectorAll(sel));

  // Remember the English text so the toggle can switch back.
  const english = new Map();
  $$("[data-i18n]").forEach((el) => english.set(el, el.textContent));

  let lang = localStorage.getItem("nomus-lang") ||
    ((navigator.language || "en").toLowerCase().startsWith("es") ? "es" : "en");
  let os = detectOs();
  let release = null;

  function t(key) {
    return (lang === "es" ? ES : EN)[key];
  }

  function detectOs() {
    const p = (navigator.userAgentData && navigator.userAgentData.platform) ||
      navigator.userAgent || navigator.platform;
    if (/win/i.test(p)) return "windows";
    if (/mac|iphone|ipad/i.test(p)) return /iphone|ipad/i.test(navigator.userAgent) ? null : "macos";
    if (/android/i.test(navigator.userAgent)) return null;
    if (/linux|x11|cros/i.test(p)) return "linux";
    return null;
  }

  function assetFor(suffix) {
    if (!release) return null;
    return release.assets.find((a) => a.name.startsWith("nomus-") && a.name.endsWith(suffix)) || null;
  }

  function size(bytes) {
    return `${(bytes / 1048576).toFixed(1)} MB`;
  }

  function render() {
    document.documentElement.lang = lang;
    $("#lang").textContent = lang === "es" ? "EN" : "ES";
    $$("[data-i18n]").forEach((el) => {
      const key = el.dataset.i18n;
      el.textContent = lang === "es" && ES[key] ? ES[key] : english.get(el);
    });

    // Platform cards: direct links to this release's files.
    $$("[data-asset]").forEach((a) => {
      const asset = assetFor(a.dataset.asset);
      if (asset) {
        a.href = asset.browser_download_url;
        a.title = `${asset.name} (${size(asset.size)})`;
      }
    });
    $$(".platform").forEach((card) => {
      card.classList.toggle("current", card.dataset.os === os);
      card.querySelector("h3").dataset.currentLabel = t("here");
    });

    // The big button: the first package of the visitor's platform.
    const primary = $("#primary-download");
    const label = $("#primary-label");
    const card = os && $(`.platform[data-os="${os}"] [data-asset]`);
    const asset = card && assetFor(card.dataset.asset);
    if (asset) {
      primary.href = asset.browser_download_url;
      label.textContent = `${t("for")} ${OS_NAMES[os]}`;
      $("#primary-info").textContent =
        `v${release.version} · ${size(asset.size)} · `;
    } else {
      primary.href = os ? FALLBACK : "#download";
      label.textContent = lang === "es" ? ES["cta.generic"] : english.get(label);
      $("#primary-info").textContent = "";
    }

    if (release) {
      $("#version").textContent = `v${release.version}`;
      const date = new Date(release.published_at);
      $("#date").textContent = isNaN(date) ? "" :
        `· ${date.toLocaleDateString(lang === "es" ? "es" : "en", { year: "numeric", month: "long", day: "numeric" })}`;
    }
  }

  $("#lang").addEventListener("click", () => {
    lang = lang === "es" ? "en" : "es";
    localStorage.setItem("nomus-lang", lang);
    render();
  });

  // The playhead in the hero runs across the 16 steps.
  $$(".steps span").forEach((s, i) => s.style.setProperty("--i", i));

  render();

  fetch(API, { headers: { Accept: "application/vnd.github+json" } })
    .then((r) => (r.ok ? r.json() : Promise.reject(new Error(`HTTP ${r.status}`))))
    .then((data) => {
      release = {
        version: data.tag_name.replace(/^v/, ""),
        published_at: data.published_at,
        assets: data.assets || [],
      };
      render();
    })
    .catch(() => {
      // Links keep pointing at the latest release page on GitHub.
      $("#version").innerHTML = `<a href="${FALLBACK}">GitHub</a>`;
    });
})();
