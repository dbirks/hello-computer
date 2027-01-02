// Event wiring for the whole site. One delegated click handler, one submit handler, and the
// small keyboard bits. `deps` ({act, render, toast}) is handed over by page.js at boot so this
// module does not need to import the core back.
import { ctx } from "./ctx.js";

const $ = (sel) => document.querySelector(sel);

let deps = null;

export function wireEvents(injected) {
  deps = injected;
  window.addEventListener("hashchange", onHashChange);

  document.addEventListener("click", async (event) => {
    const el = event.target.closest("[data-act]");
    if (!el) {
      if (ctx.shareOpen && !event.target.closest(".share-menu")) {
        ctx.shareOpen = false;
        deps.render();
      }
      return;
    }
    await handleClick(el);
  });

  document.addEventListener("submit", (event) => {
    if (event.target.id === "popup-form") {
      event.preventDefault();
      subscribePopup();
    } else if (event.target.id === "comment-form") {
      event.preventDefault();
      postComment();
    } else if (event.target.id === "search-form") {
      event.preventDefault();
      doSearch();
    }
  });

  document.addEventListener("input", (event) => {
    if (event.target.id === "popup-email") $("#popup-error").hidden = true;
    if (event.target.id === "comment-field") $("#comment-error").hidden = true;
  });

  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !$("#search-form").hidden) closeSearch();
  });
}

async function handleClick(el) {
  switch (el.dataset.act) {
    case "break-close":
      await deps.act("dismiss_breaking");
      break;
    case "accept-cookies":
      await deps.act("accept_cookies");
      break;
    case "reject-cookies":
      await deps.act("reject_cookies");
      break;
    case "manage-cookies":
      ctx.manageOpen = true;
      deps.render();
      break;
    case "back-cookies":
      ctx.manageOpen = false;
      deps.render();
      break;
    case "save-cookies": {
      const cookies = {};
      for (const input of document.querySelectorAll("#cookies-manage input[data-cookie]")) {
        cookies[input.dataset.cookie] = input.checked;
      }
      ctx.manageOpen = false;
      await deps.act("save_cookie_choices", { cookies });
      break;
    }
    case "newsletter-open":
      ctx.popupOpen = !ctx.popupOpen;
      deps.render();
      break;
    case "popup-close":
      ctx.popupOpen = false;
      await deps.act("dismiss_newsletter");
      break;
    case "popup-done":
      ctx.popupOpen = false;
      deps.render();
      break;
    case "load-more":
      await deps.act("load_more");
      break;
    case "save-article":
      await deps.act("save_article", { id: el.dataset.id });
      break;
    case "share-toggle":
      ctx.shareOpen = !ctx.shareOpen;
      deps.render();
      break;
    case "share-copy":
      await shareAction(el.dataset.id, "copy-link");
      break;
    case "share-email":
      await shareAction(el.dataset.id, "email");
      break;
    case "search-toggle":
      if ($("#search-form").hidden) openSearch();
      else closeSearch();
      break;
    case "dismiss-surprise":
      await deps.act("dismiss_surprise");
      break;
  }
}

function onHashChange() {
  const hash = decodeURIComponent(location.hash.replace(/^#/, ""));
  if (hash.startsWith("/article/")) ctx.route = { name: "article", id: hash.slice(9) };
  else if (hash.startsWith("/section/")) ctx.route = { name: "section", slug: hash.slice(9).toLowerCase() };
  else if (hash.startsWith("/search/")) ctx.route = { name: "search", query: hash.slice(8) };
  else ctx.route = { name: "front" };
  ctx.shareOpen = false;
  if (ctx.route.name === "article") {
    const known = ctx.state.articles.some((a) => a.id === ctx.route.id);
    if (known && !ctx.state.visited.includes(ctx.route.id)) {
      deps.act("open_article", { id: ctx.route.id }).then(() => window.scrollTo(0, 0));
      return; // act() re-renders
    }
  }
  deps.renderView({ scroll: "top" });
}

async function postComment() {
  const field = $("#comment-field");
  const text = field ? field.value.trim() : "";
  if (!text) {
    const error = $("#comment-error");
    if (error) error.hidden = false;
    return;
  }
  await deps.act("post_comment", { articleId: ctx.route.id, text });
  const again = $("#comment-field");
  if (again) {
    again.value = "";
    const error = $("#comment-error");
    if (error) error.hidden = true;
    again.focus({ preventScroll: true });
  }
}

async function subscribePopup() {
  const field = $("#popup-email");
  const email = field.value.trim();
  if (!/^\S+@\S+\.\S+$/.test(email)) {
    $("#popup-error").hidden = false;
    field.focus();
    return;
  }
  ctx.popupOpen = false;
  await deps.act("subscribe_newsletter", { email });
  deps.toast(`You're subscribed to the morning brief.`);
}

async function shareAction(id, via) {
  ctx.shareOpen = false;
  if (via === "copy-link") {
    try {
      await navigator.clipboard.writeText(`${location.origin}/news/#/article/${id}`);
    } catch {
      // clipboard can be blocked; the share action still counts and the toast confirms
    }
    deps.toast("Link copied to your clipboard.");
  } else {
    deps.toast("Share link ready — paste it into an email.");
  }
  await deps.act("share_article", { id, via });
}

function doSearch() {
  const query = $("#search-field").value.trim();
  closeSearch();
  if (query) location.hash = `#/search/${encodeURIComponent(query)}`;
}

function openSearch() {
  $("#search-form").hidden = false;
  $("#search-toggle").setAttribute("aria-expanded", "true");
  $("#search-field").focus();
}

function closeSearch() {
  $("#search-form").hidden = true;
  $("#search-toggle").setAttribute("aria-expanded", "false");
}
