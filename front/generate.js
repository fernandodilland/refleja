#!/usr/bin/env node
/**
 * Generador de páginas estáticas por municipio para Refleja.
 * Lee src/municipios.json y produce:
 *   - src/<slug>/index.html   (una página por municipio, SEO optimizado)
 *   - src/municipios/index.html (índice buscable de los 51 municipios)
 *   - src/sitemap.xml         (con todas las URLs)
 *   - src/llms-full.txt       (solo las líneas de apoyo y el directorio)
 *
 * Uso: node generate.js
 */
const fs = require("fs");
const path = require("path");

const SRC = path.join(__dirname, "src");
const DATA = JSON.parse(fs.readFileSync(path.join(SRC, "municipios.json"), "utf8"));
const SITE = "https://refleja.org";
const TODAY = new Date().toISOString().slice(0, 10);

const municipioResources = DATA.municipioResources;
const estatalNLResources = DATA.estatalNLResources || [];
const nationalResources = DATA.nationalResources || [];

// Lista ordenada alfabéticamente (ignorando acentos)
const muniList = Object.keys(municipioResources)
  .map((slug) => ({
    slug,
    name: municipioResources[slug].name,
    hasMunicipal:
      Array.isArray(municipioResources[slug].resources) &&
      municipioResources[slug].resources.length > 0,
  }))
  .sort((a, b) => a.name.localeCompare(b.name, "es", { sensitivity: "base" }));

// Directorio público de municipios: excluye "otro" (no es un municipio de Nuevo León).
// Se usa en la página /municipios, el menú desplegable y los datos estructurados.
// La lista completa (muniList) se mantiene para el sitemap y la generación de páginas.
const directoryList = muniList.filter((m) => m.slug !== "otro");

const LABNL_URL =
  "https://wiki.labnuevoleon.mx/index.php?title=Refleja:_Una_herramienta_para_la_concientizaci%C3%B3n_sobre_la_Violencia_de_G%C3%A9nero";

const INSTAGRAM_URL = "https://www.instagram.com/refleja__/";
const MAP_URL = "https://mapa.refleja.org";
const FACEBOOK_URL = "https://www.facebook.com/profile.php?id=61589134577377";

// --- Utilidades ---
function esc(s) {
  return String(s == null ? "" : s)
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;");
}
function attr(s) {
  return esc(s);
}
function digits(s) {
  return String(s || "").replace(/\D/g, "");
}
// Separa altContact («Atención 24/7: 828 269 1900», «Jurídica: … · Psicológica: …»).
// tel queda vacío si la parte no termina en un teléfono de 10 dígitos («Ext. 53621 y 53648»).
function altParts(s) {
  return s.split("·").map((p) => {
    const text = p.trim();
    const tel = digits(text.match(/[\d ]*$/)[0]);
    return { text, tel: tel.length === 10 ? tel : "" };
  });
}

// wa.me exige el número completo con código de país; en municipios.json van los 10 dígitos de México.
function waNumero(s) {
  const n = String(s || "").replace(/\D/g, "");
  return n.length === 10 ? "52" + n : n;
}

// --- Render de una tarjeta de recurso (estático, espejo de populateResourceCard) ---
function resourceCard(res) {
  let details = "";
  if (res.address) {
    details += `<div class="resource-detail-item"><strong>Dirección:</strong> ${esc(res.address)}</div>`;
  }
  if (res.email) {
    details += `<div class="resource-detail-item"><strong>Correo:</strong> <a href="mailto:${attr(res.email)}" style="color:var(--warm);text-decoration:none;">${esc(res.email)}</a></div>`;
  }
  const detailsHtml = details
    ? `<div class="resource-card__details">${details}</div>`
    : "";

  let links = "";
  if (res.contact) {
    links += `<a class="resource-btn resource-btn--phone" href="tel:${attr(digits(res.contact))}">📞 Llamar: ${esc(res.contact)}</a>`;
  }
  if (res.altContact) {
    altParts(res.altContact).forEach(({ text, tel }) => {
      links += tel
        ? `<a class="resource-btn resource-btn--phone" href="tel:${attr(tel)}">📞 ${esc(text)}</a>`
        : `<span class="resource-btn resource-btn--disabled">Alt: ${esc(text)}</span>`;
    });
  }
  if (res.whatsapp) {
    links += `<a class="resource-btn resource-btn--whatsapp" href="https://wa.me/${attr(waNumero(res.whatsapp))}" target="_blank" rel="noopener noreferrer">💬 WhatsApp: ${esc(res.whatsapp)}</a>`;
  }
  if (res.link) {
    links += `<a class="resource-btn resource-btn--link" href="${attr(res.link)}" target="_blank" rel="noopener noreferrer">🔗 ${esc(res.linkLabel || "Sitio Oficial")}</a>`;
  }
  const linksHtml = links
    ? `<div class="resource-card__links">${links}</div>`
    : "";

  const descHtml = res.desc
    ? `<p class="resource-card__desc">${esc(res.desc)}</p>`
    : "";

  return `<article class="resource-card"><h3>${esc(res.name)}</h3>${descHtml}${detailsHtml}${linksHtml}</article>`;
}

function resourceGroup(title, items) {
  const cards = items.map(resourceCard).join("\n");
  return `<div class="resources-group"><h3 class="resources-group-title">${title}</h3><div class="resources-grid">${cards}</div></div>`;
}

// --- Encabezado (isla superior) compartido ---
function header() {
  return `<div id="top-control-island" class="top-island">
  <div class="top-island__container">
    <div class="top-island__brand">
      <a href="/" class="muni-menu__trigger" style="text-decoration: none;">
        <span>Inicio</span>
      </a>
      <div class="muni-menu" id="muni-menu">
        <button id="muni-menu-trigger" class="muni-menu__trigger" type="button" aria-haspopup="true" aria-expanded="false" aria-controls="muni-menu-panel" title="Ver directorios por municipio de Nuevo León">
          <span class="muni-menu__trigger-icon">📍</span>
          <span class="muni-menu__trigger-text">
            <span class="text-long">Municipios de Nuevo León</span>
            <span class="text-short">Municipios</span>
          </span>
          <span class="muni-menu__trigger-caret" aria-hidden="true">▾</span>
        </button>
        <div id="muni-menu-panel" class="muni-menu__panel" role="menu" aria-label="Municipios de Nuevo León" hidden>
          <div class="muni-menu__header">
            <p class="muni-menu__title">Municipios de Nuevo León</p>
            <p class="muni-menu__subtitle">Medios de apoyo a la violencia de género</p>
          </div>
          <div class="muni-menu__search-wrap">
            <span class="muni-menu__search-icon" aria-hidden="true">🔎</span>
            <input id="muni-menu-search" class="muni-menu__search" type="text" placeholder="Buscar municipio…" autocomplete="off" aria-label="Buscar municipio" />
          </div>
          <ul id="muni-menu-list" class="muni-menu__list" role="none"></ul>
          <a href="/municipios" class="muni-menu__all">Ver los 51 municipios →</a>
        </div>
      </div>
      <a href="${MAP_URL}" class="muni-menu__trigger map-link" title="Mapa de apoyo en Nuevo León: centros de atención cerca de ti">
        <span class="muni-menu__trigger-icon" aria-hidden="true">🗺️</span>
        <span>Mapa</span>
      </a>
    </div>
    <div class="top-island__actions">
      <a href="#emergencia" class="button-urgent" title="Líneas de ayuda inmediata">
        <span class="btn-icon">🚨</span>
        <span class="btn-text btn-text--desktop">Ayuda Urgente</span>
        <span class="btn-text btn-text--mobile">Urgente</span>
      </a>
      <button id="hide-site-btn" class="button-hide" type="button" title="Salir rápidamente a un sitio neutral">
        <span class="btn-icon">👁️‍🗨️</span>
        <span>Ocultar</span>
      </button>
    </div>
  </div>
</div>`;
}

function footer() {
  return `<footer class="footer">
  <a class="footer-emergency" href="tel:911">
    <span class="footer-emergency__icon" aria-hidden="true">🚨</span>
    <span class="footer-emergency__text">Emergencias <strong>911</strong></span>
  </a>
  <div class="footer-credit">
    <a href="${LABNL_URL}" target="_blank" rel="noopener noreferrer">Proyecto Ciudadano creado en LABNL</a>
  </div>
  <nav class="footer-nav" aria-label="Directorio de municipios">
    <a href="/municipios">Medios de apoyo por municipio de Nuevo León</a>
    <span aria-hidden="true">·</span>
    <a href="${MAP_URL}">Mapa de apoyo de Nuevo León</a>
  </nav>
  <nav class="footer-social" aria-label="Redes sociales de Refleja">
    <a class="footer-social__link" href="${INSTAGRAM_URL}" target="_blank" rel="noopener noreferrer">
      <span class="footer-social__icon" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <rect x="2" y="2" width="20" height="20" rx="5" ry="5" />
          <path d="M16 11.37A4 4 0 1 1 12.63 8 4 4 0 0 1 16 11.37z" />
          <line x1="17.5" y1="6.5" x2="17.51" y2="6.5" />
        </svg>
      </span>
      <span>Instagram</span>
    </a>
    <a class="footer-social__link" href="${attr(FACEBOOK_URL)}" target="_blank" rel="noopener noreferrer">
      <span class="footer-social__icon" aria-hidden="true">
        <svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
          <path d="M18 2h-3a5 5 0 0 0-5 5v3H7v4h3v8h4v-8h3l1-4h-4V7a1 1 0 0 1 1-1h3z" />
        </svg>
      </span>
      <span>Facebook</span>
    </a>
  </nav>
</footer>`;
}

function meshBg() {
  return `<div class="mesh-background" aria-hidden="true"><div class="blob blob-1"></div><div class="blob blob-2"></div><div class="blob blob-3"></div><div class="blob blob-4"></div></div>`;
}

function muniListScript() {
  const compact = directoryList.map((m) => ({
    slug: m.slug,
    name: m.name,
    hasMunicipal: m.hasMunicipal,
  }));
  return `<script>window.__MUNI_LIST__=${JSON.stringify(compact)};</script>`;
}

function headCommon(title, description, canonical, extraLd) {
  return `<meta charset="UTF-8" />
<meta name="viewport" content="width=device-width, initial-scale=1.0" />
<meta name="description" content="${attr(description)}" />
<link rel="canonical" href="${attr(canonical)}" />
<meta property="og:type" content="website" />
<meta property="og:site_name" content="Refleja" />
<meta property="og:title" content="${attr(title)}" />
<meta property="og:description" content="${attr(description)}" />
<meta property="og:url" content="${attr(canonical)}" />
<meta property="og:locale" content="es_MX" />
<meta name="twitter:card" content="summary_large_image" />
<title>${esc(title)}</title>
<link rel="preconnect" href="https://fonts.googleapis.com" />
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin />
<link href="https://fonts.googleapis.com/css2?family=Archivo:wght@500;700;800;900&family=Inter:wght@400;500;600;700&display=swap" rel="stylesheet" />
<link rel="stylesheet" href="/styles.css" />
${extraLd || ""}`;
}

// --- Página de un municipio ---
function municipioPage(slug) {
  const m = municipioResources[slug];
  const name = m.name;
  const hasMunicipal = m.resources && m.resources.length > 0;
  const h1 = `Medios de Apoyo a la Violencia de Género en ${name}`;
  const h1Html = `Medios de Apoyo a la Violencia de Género en <span class="muni-hero__name">${esc(name)}</span>`;
  const title = `${h1} | Refleja`;
  // "otro" ("No vivo en Nuevo León") no es un municipio: no se le añade el estado.
  const isMunicipio = slug !== "otro";
  // Ubicación completa que se repite en la meta descripción y en el texto de la página.
  const place = isMunicipio ? `${name}, Nuevo León, México` : name;
  const placeHtml = isMunicipio
    ? `<strong>${esc(name)}</strong>, Nuevo León, México`
    : `<strong>${esc(name)}</strong>`;
  // Meta descripción ≤ ~160 caracteres, con el municipio, "violencia",
  // "medios de apoyo" y "Nuevo León, México".
  const description = !isMunicipio
    ? `Medios de apoyo si vives violencia de género y no vives en Nuevo León, México: líneas nacionales gratuitas y confidenciales, disponibles 24/7 en todo el país.`
    : hasMunicipal
    ? `Medios de apoyo si vives violencia de género en ${place}: teléfonos, WhatsApp y oficinas gratuitas y confidenciales.`
    : `Medios de apoyo si vives violencia de género en ${place}: líneas estatales y nacionales gratuitas, confidenciales y 24/7.`;
  const canonical = `${SITE}/${slug}`;

  const lead = !isMunicipio
    ? `Si vives violencia de género y <strong>no vives en Nuevo León</strong>, no estás sola. Aquí reunimos las líneas nacionales de apoyo —gratuitas y confidenciales— disponibles las 24 horas en todo México.`
    : hasMunicipal
    ? `Si vives violencia de género en ${placeHtml}, no estás sola. Aquí reunimos los medios de apoyo municipales, estatales y nacionales —gratuitos y confidenciales— para orientarte, acompañarte y protegerte.`
    : `Reunimos los medios de apoyo contra la violencia de género disponibles en ${placeHtml}. Aunque no identificamos una oficina municipal dedicada, los recursos estatales y nacionales que aparecen aquí son gratuitos, confidenciales y cubren todo el estado.`;

  const municipalSection = hasMunicipal
    ? resourceGroup(`📍 Apoyo municipal en ${esc(name)}`, m.resources)
    : `<div class="resources-group"><h3 class="resources-group-title">📍 Apoyo municipal en ${esc(name)}</h3><div class="note"><strong>Nota · </strong>No identificamos una instancia municipal específica de atención a la violencia de género en ${esc(name)}. Utiliza los recursos estatales (válidos en todo Nuevo León) y las líneas nacionales que aparecen abajo; están disponibles para ti las 24 horas.</div></div>`;

  const ld = {
    "@context": "https://schema.org",
    "@type": "WebPage",
    name: h1,
    description: description,
    url: canonical,
    inLanguage: "es-MX",
    isPartOf: { "@type": "WebSite", name: "Refleja", url: SITE },
    about: {
      "@type": "Place",
      name: place,
    },
  };
  const breadcrumbLd = {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: [
      { "@type": "ListItem", position: 1, name: "Inicio", item: SITE + "/" },
      { "@type": "ListItem", position: 2, name: "Municipios", item: SITE + "/municipios" },
      { "@type": "ListItem", position: 3, name: name, item: canonical },
    ],
  };
  const ldScript = `<script type="application/ld+json">${JSON.stringify(ld)}</script>\n<script type="application/ld+json">${JSON.stringify(breadcrumbLd)}</script>`;

  return `<!doctype html>
<html lang="es">
<head>
${headCommon(title, description, canonical, ldScript)}
</head>
<body class="stage-municipio">
<script>window.__REFLEJA_MUNI__=${JSON.stringify(slug)};</script>
${meshBg()}
${header()}
<main class="page-shell">
  <article class="card muni-hero">
    <div class="pill">Nuevo León</div>
    <h1>${h1Html}</h1>
    <p class="muni-hero__lead">${lead}</p>

    <div class="muni-emergency" id="emergencia">
      <div class="muni-emergency__text">
        <strong>¿Estás en peligro ahora?</strong>
        <span>Llama sin costo, disponible 24/7 en todo México.</span>
      </div>
      <a class="muni-emergency__call" href="tel:911">911 <span>Emergencias</span></a>
    </div>

    <div class="muni-section">
      ${municipalSection}
      ${resourceGroup("🏛️ Apoyo estatal (todo Nuevo León)", estatalNLResources)}
      ${resourceGroup("📞 Líneas nacionales de apoyo (24/7)", nationalResources)}
    </div>

    <a href="/municipios" class="muni-back-link">← Ver todos los municipios de Nuevo León</a>
  </article>

  <section class="card muni-cta">
    <div class="pill">Test confidencial</div>
    <h2>¿Quieres saber si lo que vives es violencia?</h2>
    <p>Haz el autoescaneo de Refleja: breve, confidencial y gratuito. Reconocer es el primer paso.</p>
    <a href="/" class="button button--start">Hacer el test</a>
  </section>

  ${footer()}
</main>
${muniListScript()}
<script src="/analytics.js"></script>
<script src="/municipio.js"></script>
</body>
</html>`;
}

// --- Página índice /municipios ---
function indexPage() {
  const title = "Municipios de Nuevo León · Medios de Apoyo a la Violencia de Género | Refleja";
  const description =
    "Directorio por municipio de los medios de apoyo a la violencia de género en los 51 municipios de Nuevo León: teléfonos, WhatsApp y oficinas municipales, estatales y nacionales.";
  const canonical = `${SITE}/municipios`;

  const cards = directoryList
    .map((m, i) => {
      const tagClass = m.hasMunicipal
        ? "muni-menu__item-tag--muni"
        : "muni-menu__item-tag--state";
      const tagText = m.hasMunicipal ? "Municipal" : "Estatal";
      return `<a class="muni-index-card" style="--i:${i}" href="/${m.slug}" data-name="${attr(m.name)}"><span>${esc(m.name)}</span><span class="muni-menu__item-tag ${tagClass}">${tagText}</span></a>`;
    })
    .join("\n");

  const itemListLd = {
    "@context": "https://schema.org",
    "@type": "ItemList",
    name: "Municipios de Nuevo León",
    itemListElement: directoryList.map((m, i) => ({
      "@type": "ListItem",
      position: i + 1,
      name: m.name,
      url: `${SITE}/${m.slug}`,
    })),
  };
  const breadcrumbLd = {
    "@context": "https://schema.org",
    "@type": "BreadcrumbList",
    itemListElement: [
      { "@type": "ListItem", position: 1, name: "Inicio", item: SITE + "/" },
      { "@type": "ListItem", position: 2, name: "Municipios", item: canonical },
    ],
  };
  const ldScript = `<script type="application/ld+json">${JSON.stringify(itemListLd)}</script>\n<script type="application/ld+json">${JSON.stringify(breadcrumbLd)}</script>`;

  return `<!doctype html>
<html lang="es">
<head>
${headCommon(title, description, canonical, ldScript)}
</head>
<body class="stage-municipios">
${meshBg()}
${header()}
<main class="page-shell">
  <article class="card muni-hero">
    <div class="pill">Directorio estatal</div>
    <h1>Municipios de Nuevo León</h1>
    <p class="muni-hero__lead">Encuentra los <strong>medios de apoyo a la violencia de género</strong> en cada uno de los 51 municipios de Nuevo León. Selecciona tu municipio para ver teléfonos, WhatsApp, correos y oficinas de apoyo gratuitas y confidenciales.</p>

    <div class="muni-emergency" id="emergencia">
      <div class="muni-emergency__text">
        <strong>¿Estás en peligro ahora?</strong>
        <span>Llama sin costo, disponible 24/7 en todo México.</span>
      </div>
      <a class="muni-emergency__call" href="tel:911">911 <span>Emergencias</span></a>
    </div>

    <div class="muni-index-search-wrap">
      <span class="muni-menu__search-icon" aria-hidden="true">🔎</span>
      <input id="muni-index-search" class="muni-index-search" type="text" placeholder="Buscar tu municipio…" autocomplete="off" aria-label="Buscar municipio" />
    </div>

    <div id="muni-index-grid" class="muni-index-grid">
      ${cards}
    </div>
    <p id="muni-index-empty" class="muni-menu__empty" style="display:none;">No se encontró ese municipio.</p>
  </article>

  <section class="card muni-cta">
    <div class="pill">Test confidencial</div>
    <h2>¿Quieres saber si lo que vives es violencia?</h2>
    <p>Haz el autoescaneo de Refleja: breve, confidencial y gratuito. Reconocer es el primer paso.</p>
    <a href="/" class="button button--start">Hacer el test</a>
  </section>

  ${footer()}
</main>
${muniListScript()}
<script src="/analytics.js"></script>
<script src="/municipio.js"></script>
</body>
</html>`;
}

// --- Sitemap ---
function sitemap() {
  const urls = [];
  urls.push({ loc: `${SITE}/`, priority: "1.0", changefreq: "monthly" });
  urls.push({ loc: `${SITE}/municipios`, priority: "0.9", changefreq: "monthly" });
  muniList.forEach((m) => {
    urls.push({ loc: `${SITE}/${m.slug}`, priority: "0.7", changefreq: "monthly" });
  });
  const body = urls
    .map(
      (u) =>
        `  <url>\n    <loc>${u.loc}</loc>\n    <lastmod>${TODAY}</lastmod>\n    <changefreq>${u.changefreq}</changefreq>\n    <priority>${u.priority}</priority>\n  </url>`
    )
    .join("\n");
  return `<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9">\n${body}\n</urlset>\n`;
}

// --- Guía para IA (llms-full.txt) ---
// La introducción y el cierre se escriben a mano en el propio archivo; aquí se rehace
// lo que va de «Líneas de emergencia» a «Fuente y uso» con los datos de municipios.json.
function llmsResource(res) {
  const datos = [
    res.contact && `Tel: ${res.contact}`,
    res.altContact,
    res.whatsapp && `WhatsApp: ${res.whatsapp}`,
    res.email && `Email: ${res.email}`,
    res.address && `Dirección: ${res.address}`,
  ].filter(Boolean);
  let out = `- **${res.name}**${datos.length ? ` — ${datos.join(" · ")}` : ""}`;
  if (res.desc) out += `\n  ${res.desc}`;
  if (res.link) out += `\n  Enlace: ${res.link}`;
  return out;
}

function llmsFull(actual) {
  const ini = actual.indexOf("## Líneas de emergencia");
  const fin = actual.indexOf("## Fuente y uso");
  if (ini < 0 || fin < ini) {
    throw new Error("llms-full.txt: faltan los títulos «Líneas de emergencia» o «Fuente y uso»");
  }
  const municipios = Object.keys(municipioResources).map((slug) => {
    const m = municipioResources[slug];
    const cuerpo =
      m.resources && m.resources.length > 0
        ? m.resources.map(llmsResource).join("\n")
        : "Sin institución municipal registrada aún. Usa las líneas estatales y nacionales de apoyo listadas arriba.";
    return `### ${m.name} (${SITE}/${slug})\n\n${cuerpo}`;
  });
  const bloques = [
    "## Líneas de emergencia (todo México)",
    nationalResources.map(llmsResource).join("\n"),
    "## Líneas y recursos estatales (Nuevo León)",
    estatalNLResources.map(llmsResource).join("\n"),
    "## Directorio de apoyo por municipio",
    `Cada municipio tiene su página en ${SITE}/<slug>`,
    ...municipios,
  ];
  return actual.slice(0, ini) + bloques.join("\n\n") + "\n\n" + actual.slice(fin);
}

// --- Escritura ---
let count = 0;
Object.keys(municipioResources).forEach((slug) => {
  const dir = path.join(SRC, slug);
  fs.mkdirSync(dir, { recursive: true });
  fs.writeFileSync(path.join(dir, "index.html"), municipioPage(slug), "utf8");
  count++;
});

fs.mkdirSync(path.join(SRC, "municipios"), { recursive: true });
fs.writeFileSync(path.join(SRC, "municipios", "index.html"), indexPage(), "utf8");

fs.writeFileSync(path.join(SRC, "sitemap.xml"), sitemap(), "utf8");

const LLMS_FULL = path.join(SRC, "llms-full.txt");
fs.writeFileSync(LLMS_FULL, llmsFull(fs.readFileSync(LLMS_FULL, "utf8")), "utf8");

console.log(`✓ Generadas ${count} páginas de municipio + /municipios + sitemap.xml + llms-full.txt`);
console.log(`  Con instancia municipal: ${muniList.filter((m) => m.hasMunicipal).length}`);
console.log(`  Solo estatal/nacional:   ${muniList.filter((m) => !m.hasMunicipal).length}`);
