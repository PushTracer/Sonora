// Installed at document creation for every Sonora window and child frame.
// Keep bubbling so app-owned actions can handle a right click normally.
window.addEventListener("contextmenu", (event) => event.preventDefault(), true);
window.addEventListener("keydown", (event) => {
  if (event.key === "ContextMenu" || (event.shiftKey && event.key === "F10")) {
    event.preventDefault();
  }
}, true);
