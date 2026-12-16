// Runs in the isolated world: the DOM is shared with the page, the site's own JS variables are not.
[...document.querySelectorAll("[data-job-id]")].map((card) => ({
  id: card.dataset.jobId,
  url: card.querySelector("a")?.href,
  title: card.querySelector("h2, h3")?.textContent.trim(),
}));
