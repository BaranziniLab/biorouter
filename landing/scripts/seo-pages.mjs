// The one list of every page on biorouter.ucsf.edu and what search engines and
// link previews should read in its head.
//
// build-seo.mjs writes a generated block into each page's <head> from this list,
// check-seo.mjs holds the published tree to it, and the deploy writes
// sitemap.xml from it. Edit a title or a description here, then run
//   node landing/scripts/build-seo.mjs
// from the repository root. Never edit the block between the SEO:BEGIN and
// SEO:END markers in a page by hand: the deploy's --check refuses it.
//
// Every landing/*.html must have an entry, or check-seo.mjs fails.
//
// Fields:
//   file         The published page, relative to landing/.
//   source       The file build-seo.mjs edits, relative to landing/. Only
//                docs.html differs: it is assembled from docs/website/shell.html
//                by assemble-docs.mjs, so its head is written there.
//   kind         'page' (indexed, full block), 'redirect' (a meta refresh page
//                that keeps only a canonical to its target) or 'noindex'.
//   canonical    The page's absolute URL. A redirect's is its target's.
//   title        Under about 60 characters, unique, and it names Biorouter.
//   description  110 to 160 characters, unique, factual, with no version number
//                and no counts, because nothing rewrites this block on release.
//   breadcrumb   The page's name in its Home -> page BreadcrumbList.
//   sitemap      Whether sitemap.xml lists it.
//   lastmodFrom  The files, relative to landing/, whose last commit is the
//                page's <lastmod>: the page source and its own stylesheet and
//                script. A trailing slash means a folder.

export const SITE = 'https://biorouter.ucsf.edu';
export const HOME_URL = `${SITE}/`;

export const OG_IMAGE = {
  path: 'assets/og/biorouter-card.png',
  url: `${SITE}/assets/og/biorouter-card.png`,
  width: 1200,
  height: 630,
  // A budget that keeps the preview image quick to fetch; render-og-card.mjs
  // and check-seo.mjs both hold the PNG under it.
  maxBytes: 300 * 1024,
  alt: 'Biorouter, the open-source AI research environment for biomedical science, from the Baranzini Lab at UCSF',
};

/** The home page's structured data: who makes Biorouter and what it is. */
export const ORGANIZATION = {
  id: `${SITE}/#organization`,
  name: 'Baranzini Lab',
  url: 'https://baranzinilab.ucsf.edu/',
  parent: { name: 'University of California, San Francisco', url: 'https://www.ucsf.edu/' },
  // landing/icon.png is 512 x 512, above the 112 x 112 Google asks a logo to be.
  logo: `${SITE}/icon.png`,
  sameAs: ['https://github.com/BaranziniLab'],
};

export const WEBSITE = {
  id: `${SITE}/#website`,
  name: 'Biorouter',
  alternateName: 'UCSF Biorouter',
};

export const SOFTWARE = {
  id: `${SITE}/#software`,
  name: 'Biorouter',
  description:
    'A free, open-source AI research environment for biomedical science, with a desktop app, a command line tool and browser access, that works with local, institutional or commercial models.',
  // Google's list has no category for research software; DeveloperApplication
  // is the one research/g3-structured-data.md recommends.
  applicationCategory: 'DeveloperApplication',
  operatingSystem: 'macOS, Windows, Linux',
  license: 'https://www.apache.org/licenses/LICENSE-2.0',
  downloadUrl: `${SITE}/download.html`,
  sameAs: ['https://github.com/BaranziniLab/biorouter'],
};

export const PAGES = [
  {
    file: 'index.html',
    source: 'index.html',
    kind: 'page',
    canonical: HOME_URL,
    title: 'Biorouter: open-source biomedical AI research environment',
    description:
      'Free AI research environment for biomedical science from the Baranzini Lab at UCSF. Desktop app, CLI or browser, with local, institutional or commercial models.',
    breadcrumb: 'Home',
    sitemap: true,
    lastmodFrom: ['index.html', 'home.css', 'home.js'],
  },
  {
    file: 'download.html',
    source: 'download.html',
    kind: 'page',
    canonical: `${SITE}/download.html`,
    title: 'Download Biorouter for macOS, Windows and Linux',
    description:
      'Download the Biorouter desktop app for macOS, Windows and Linux, with the biorouter command line tool included, or command line packages for Linux servers.',
    breadcrumb: 'Download',
    sitemap: true,
    lastmodFrom: ['download.html', 'download.css', 'download.js'],
  },
  {
    file: 'docs.html',
    source: '../docs/website/shell.html',
    kind: 'page',
    canonical: `${SITE}/docs.html`,
    title: 'Biorouter documentation: install, models and extensions',
    description:
      'How to install and use Biorouter: models and providers, private and public chats, extensions and skills, workflows, knowledge bases, Crew and the command line.',
    breadcrumb: 'Docs',
    sitemap: true,
    lastmodFrom: ['../docs/website/shell.html', '../docs/website/pages/', 'docs.css', 'docs.js'],
  },
  {
    file: 'baam.html',
    source: 'baam.html',
    kind: 'page',
    canonical: `${SITE}/baam.html`,
    title: 'BAAM: the Biorouter AI Agent Marketplace',
    description:
      'Browse BAAM, the Biorouter AI Agent Marketplace: MCP extensions, skills and workflows for biomedical research, installable from the app or as files.',
    breadcrumb: 'BAAM',
    sitemap: true,
    lastmodFrom: ['baam.html', 'baam.css', 'baam.js', 'baam-details.js'],
  },
  {
    file: 'about.html',
    source: 'about.html',
    kind: 'page',
    canonical: `${SITE}/about.html`,
    title: 'About Biorouter: the Baranzini Lab team at UCSF',
    description:
      'Biorouter is built by the Baranzini Lab at UCSF and released under the Apache 2.0 license. Meet the team and collaborators, and read the release updates.',
    breadcrumb: 'About',
    sitemap: true,
    lastmodFrom: ['about.html', 'about.css'],
  },
  {
    file: 'faq.html',
    source: 'faq.html',
    kind: 'page',
    canonical: `${SITE}/faq.html`,
    title: 'Biorouter FAQ: cost, models, privacy, platforms and help',
    description:
      'Answers about Biorouter: cost and license, supported systems, which models it can use, how privacy tiers work, MCP extensions and BAAM, and how to get help.',
    breadcrumb: 'FAQ',
    sitemap: true,
    lastmodFrom: ['faq.html', 'guides.css'],
  },
  {
    file: 'local-models.html',
    source: 'local-models.html',
    kind: 'page',
    canonical: `${SITE}/local-models.html`,
    title: 'Run local AI models in Biorouter with Llama Server or Ollama',
    description:
      'Run open models on your own computer with Biorouter, through the bundled Llama Server or Ollama: setup, memory needs, what stays local and switching models.',
    breadcrumb: 'Local models',
    sitemap: true,
    lastmodFrom: ['local-models.html', 'guides.css'],
  },
  {
    file: 'mcp-client.html',
    source: 'mcp-client.html',
    kind: 'page',
    canonical: `${SITE}/mcp-client.html`,
    title: 'Biorouter as an MCP client: extensions, skills and BAAM',
    description:
      'Biorouter is an MCP client: use its built-in extensions, install more from BAAM, add your own stdio or streamable HTTP server, and see how privacy tiers apply.',
    breadcrumb: 'MCP client',
    sitemap: true,
    lastmodFrom: ['mcp-client.html', 'guides.css'],
  },
  {
    file: 'browser-access.html',
    source: 'browser-access.html',
    kind: 'page',
    canonical: `${SITE}/browser-access.html`,
    title: 'Use Biorouter in a web browser with biorouter serve',
    description:
      'Run biorouter serve on a Linux server, in a container or on JupyterHub and open the Biorouter interface in a browser, through an SSH tunnel or HTTPS proxy.',
    breadcrumb: 'Browser access',
    sitemap: true,
    lastmodFrom: ['browser-access.html', 'guides.css'],
  },
  {
    file: 'knowledge-bases.html',
    source: 'knowledge-bases.html',
    kind: 'page',
    canonical: `${SITE}/knowledge-bases.html`,
    title: 'Biorouter knowledge bases: a research wiki from your sources',
    description:
      'A Biorouter knowledge base turns your papers, files and notes into linked Markdown pages with git history, credibility grades, a graph view and export.',
    breadcrumb: 'Knowledge bases',
    sitemap: true,
    lastmodFrom: ['knowledge-bases.html', 'guides.css'],
  },
  {
    file: 'r-and-python.html',
    source: 'r-and-python.html',
    kind: 'page',
    canonical: `${SITE}/r-and-python.html`,
    title: 'Biorouter for R and Python: gptr, scripts and Jupyter',
    description:
      'Use Biorouter with R and Python: work in an open R session through gptr, run scripts in a project folder, ask @Biorouter in JupyterLab and add skills from BAAM.',
    breadcrumb: 'R and Python',
    sitemap: true,
    lastmodFrom: ['r-and-python.html', 'guides.css'],
  },
  {
    file: 'skills.html',
    source: 'skills.html',
    kind: 'redirect',
    canonical: `${SITE}/baam.html`,
    sitemap: false,
  },
  {
    file: 'intro.html',
    source: 'intro.html',
    kind: 'redirect',
    canonical: HOME_URL,
    sitemap: false,
  },
  {
    file: '404.html',
    source: '404.html',
    kind: 'noindex',
    title: 'Page not found · Biorouter',
    description:
      'This page does not exist on biorouter.ucsf.edu. Go to the Biorouter home page, the download page, the documentation, BAAM or the FAQ.',
    sitemap: false,
  },
];

/** The site URL a published file is served at: `/` for index.html. */
export const urlOfFile = (file) => (file === 'index.html' ? HOME_URL : `${SITE}/${file}`);

/**
 * The published file a site URL names, or null when the URL is not on this
 * site. A trailing `/` and `/index.html` both name index.html; a #fragment or
 * ?query is dropped.
 */
export const fileOfUrl = (url) => {
  if (!url.startsWith(`${SITE}/`)) return null;
  const path = url.slice(SITE.length + 1).replace(/[?#].*$/, '');
  if (path === '' || path === 'index.html') return 'index.html';
  if (path.endsWith('/')) return `${path}index.html`;
  return path;
};
