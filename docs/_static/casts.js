// Recordings: <div class="cast" data-src="casts/NAME.cast"></div>, played
// by asciinema-player (its path relative to the page).
document.addEventListener("DOMContentLoaded", () => {
  for (const cast of document.querySelectorAll("div.cast")) {
    AsciinemaPlayer.create(cast.dataset.src, cast, {
      fit: "width", idleTimeLimit: 2, poster: "npt:0:3", loop: true,
    });
  }
});
