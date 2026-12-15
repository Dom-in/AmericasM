// Adds - and + buttons around the creator and shop number fields. The inputs stay the same
// elements, so app.js reads them as before; each step fires the events typing would.
(function () {
  "use strict";

  function step(input, dir) {
    const min = input.min === "" ? -Infinity : Number(input.min);
    const max = input.max === "" ? Infinity : Number(input.max);
    const cur = Number(input.value) || 0;
    const next = Math.max(min, Math.min(max, cur + dir));
    if (next === cur) {
      return;
    }
    input.value = String(next);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  }

  function button(label, aria, input, dir) {
    const b = document.createElement("button");
    b.type = "button";
    b.className = "step-btn";
    b.textContent = label;
    b.tabIndex = -1;
    b.setAttribute("aria-label", aria);
    b.addEventListener("click", function () {
      step(input, dir);
    });
    return b;
  }

  function wrap(input) {
    const box = document.createElement("div");
    box.className = "stepper";
    input.parentNode.insertBefore(box, input);
    box.appendChild(button("−", "Previous", input, -1));
    box.appendChild(input);
    box.appendChild(button("+", "Next", input, 1));
  }

  document.addEventListener("DOMContentLoaded", function () {
    document.querySelectorAll(".studio-scroll input[type='number'].input").forEach(wrap);
  });
})();
