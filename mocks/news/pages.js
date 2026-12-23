// Renders the four page types (front, section, article, search) into #main as HTML strings.
// All interaction is delegated in handlers.js; this module only builds markup.
import { GRID_INITIAL, GRID_STEP } from "./app.mjs";
import { escapeText } from "./overlays.js";

const esc = escapeText;

/** The lead story is a01; the grid shows unranked articles six at a time. */
function gridPool(state) {
  return state.articles.filter((a) => a.mostReadRank === null && a.id !== "a01");
}

function card(a, labelPrefix) {
  return `<article class="card">
    <div class="kicker">${esc(a.section)}</div>
    <h3><a href="#/article/${a.id}" data-label="${esc(labelPrefix)}: ${esc(a.title)}">${esc(a.title)}</a></h3>
    <p class="byline">By ${esc(a.byline)} · ${esc(a.date)}</p>
  </article>`;
}

function frontPage(state) {
  const lead = state.articles.find((a) => a.id === "a01");
  const pool = gridPool(state);
  const shown = GRID_INITIAL + (state.loadedPages - 1) * GRID_STEP;
  const cards = pool.slice(0, shown);
  const exhausted = shown >= pool.length;
  const mostRead = state.articles
    .filter((a) => a.mostReadRank !== null)
    .sort((a, b) => a.mostReadRank - b.mostReadRank);
  return `<div class="container">
    <div class="front-layout">
      <div class="front-main">
        <article class="lead">
          <div class="kicker">${esc(lead.section)}</div>
          <h1><a href="#/article/${lead.id}" data-label="Lead story: ${esc(lead.title)}">${esc(lead.title)}</a></h1>
          <p class="lead-dek">${esc(lead.paragraphs[0])}</p>
          <p class="byline">By ${esc(lead.byline)} · ${esc(lead.date)}</p>
        </article>
        <section class="grid" aria-label="Top stories">
          ${cards.map((a) => card(a, "Story")).join("")}
        </section>
        <div class="loadmore-wrap">
          ${exhausted
            ? '<p class="end-note">You are all caught up.</p>'
            : '<button type="button" class="btn-load" data-act="load-more" data-label="Load more stories button">Load more stories</button>'}
        </div>
      </div>
      <aside class="mostread" aria-label="Most read">
        <h2>Most read</h2>
        <ol>
          ${mostRead.map((a) => `<li>
            <span class="mr-num">${a.mostReadRank}</span>
            <span class="mr-body">
              <a href="#/article/${a.id}" data-label="Most read number ${a.mostReadRank}: ${esc(a.title)}">${esc(a.title)}</a>
              <span class="mr-meta">${esc(a.section)}</span>
            </span>
          </li>`).join("")}
        </ol>
      </aside>
    </div>
  </div>`;
}

function sectionPage(state, route) {
  const name = route.slug.charAt(0).toUpperCase() + route.slug.slice(1);
  const stories = state.articles.filter((a) => a.section.toLowerCase() === route.slug);
  return `<div class="container">
    <h1 class="page-title">${esc(name)}</h1>
    <p class="result-count">${stories.length} stories</p>
    <section class="grid" aria-label="${esc(name)} stories">
      ${stories.map((a) => card(a, "Story")).join("")}
    </section>
  </div>`;
}

function searchPage(state, route) {
  const q = route.query.toLowerCase();
  const matches = state.articles.filter((a) =>
    [a.title, a.byline, a.section].join(" ").toLowerCase().includes(q));
  return `<div class="container">
    <h1 class="page-title">Results for “${esc(route.query)}”</h1>
    <p class="result-count">${matches.length} ${matches.length === 1 ? "story" : "stories"}</p>
    ${matches.length === 0
      ? '<p class="no-results">Nothing matched that search. Try a place, a reporter or a section.</p>'
      : `<section class="grid" aria-label="Search results">${matches.map((a) => card(a, "Story")).join("")}</section>`}
  </div>`;
}

function articlePage(state, route, opts) {
  const a = state.articles.find((x) => x.id === route.id);
  if (!a) return notFoundPage();
  const saved = state.saved.includes(a.id);
  const comments = state.comments.filter((c) => c.articleId === a.id);
  const related = state.articles.filter((x) => x.section === a.section && x.id !== a.id).slice(0, 4);
  const shareMenu = opts.shareOpen
    ? `<div class="share-menu" role="menu" aria-label="Share options">
        <button type="button" role="menuitem" data-act="share-copy" data-id="${a.id}" data-label="Copy link menu item">
          <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M6.5 9.5 L9.5 6.5 M5.5 8 L4 9.5 A2.3 2.3 0 0 0 7.2 12.7 L8.7 11.2 M8 4.8 L9.5 3.3 A2.3 2.3 0 0 1 12.7 6.5 L11.2 8"/></svg>
          Copy link
        </button>
        <button type="button" role="menuitem" data-act="share-email" data-id="${a.id}" data-label="Share by email menu item">
          <svg width="15" height="15" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><rect x="2" y="3.5" width="12" height="9" rx="1.5"/><path d="M2.8 4.5 L8 8.8 L13.2 4.5"/></svg>
          Email
        </button>
      </div>`
    : "";
  return `<div class="container article-page">
    <article class="article">
      <div class="kicker">${esc(a.section)}</div>
      <h1>${esc(a.title)}</h1>
      <div class="article-meta">
        <p class="byline">By ${esc(a.byline)} · ${esc(a.date)}</p>
        <div class="article-actions" id="share-wrap">
          <button type="button" class="act-btn${saved ? " saved" : ""}" data-act="save-article" data-id="${a.id}"
            data-label="${saved ? "Unsave article button" : "Save article button"}" aria-pressed="${saved}">
            <svg width="14" height="14" viewBox="0 0 16 16" fill="${saved ? "currentColor" : "none"}" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M4 2.5 h8 V14 L8 11 L4 14 Z"/></svg>
            ${saved ? "Saved" : "Save"}
          </button>
          <button type="button" class="act-btn" data-act="share-toggle" data-label="Share article button" aria-expanded="${opts.shareOpen}">
            <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="1.5" aria-hidden="true"><path d="M8 10 V2.5 M5.2 5.3 L8 2.5 L10.8 5.3 M3.5 9.5 V13 h9 V9.5"/></svg>
            Share
          </button>
          ${shareMenu}
        </div>
      </div>
      <div class="article-body">
        ${a.paragraphs.map((p, i) => `<p${i === 0 ? ' class="article-lede"' : ""}>${esc(p)}</p>`).join("\n        ")}
      </div>
    </article>
    <section class="comments" aria-label="Comments">
      <h2>Comments <span class="muted">(${comments.length})</span></h2>
      ${comments.length === 0
        ? '<p class="comment-empty">No comments yet. Be the first to weigh in.</p>'
        : `<ul class="comment-list">${comments.map((c) => `<li class="comment">
            <div class="comment-head">Ledger reader</div>
            <p>${esc(c.text)}</p>
          </li>`).join("")}</ul>`}
      <form class="comment-form" id="comment-form">
        <textarea id="comment-field" rows="3" placeholder="Join the conversation" data-label="Comment text box" aria-label="Write a comment"></textarea>
        <p class="field-error" id="comment-error" hidden>Write a comment first.</p>
        <div class="comment-form-row">
          <button type="submit" class="btn-primary" data-label="Post comment button">Post comment</button>
        </div>
      </form>
    </section>
    <section class="related" aria-label="Related stories">
      <h2>Related stories</h2>
      <section class="grid grid-4">
        ${related.map((r) => card(r, "Related story")).join("")}
      </section>
    </section>
  </div>`;
}

function notFoundPage() {
  return `<div class="container notfound">
    <h1 class="page-title">Story not found</h1>
    <p class="no-results">That page may have been moved or never existed.</p>
    <p><a class="back-link" href="#/" data-label="Back to front page link">Back to the front page</a></p>
  </div>`;
}

export function renderMain(state, route, opts) {
  let html;
  if (route.name === "article") html = articlePage(state, route, opts);
  else if (route.name === "section") html = sectionPage(state, route);
  else if (route.name === "search") html = searchPage(state, route);
  else html = frontPage(state);
  document.getElementById("main").innerHTML = html;
}