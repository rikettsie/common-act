// Form helpers, on top of forms that work without JavaScript.
//
// - Every edited field is marked (`data-changed` on the field and its
//   label) until it is back to the value the server sent.
// - On edit forms (`data-track-changes`), the save button stays inactive,
//   with a short explanation, until something changes; `data-unsaved` (a
//   refused save, shown again with the values typed) keeps it active.
// - Leaving the page with unsaved changes on such a form asks first.
(() => {
  "use strict";

  const NOT_EDITABLE = new Set(["hidden", "submit", "button", "reset", "image", "file"]);
  const NO_CHANGES = "Aucune modification à enregistrer";

  function isEditable(field) {
    return field instanceof HTMLElement
      && field.matches("input, textarea, select")
      && !NOT_EDITABLE.has(field.type)
      && field.name !== "";
  }

  function isChanged(field) {
    if (field.type === "checkbox" || field.type === "radio") {
      return field.checked !== field.defaultChecked;
    }
    if (field.tagName === "SELECT") {
      return Array.from(field.options).some((option) => option.selected !== option.defaultSelected);
    }
    return field.value !== field.defaultValue;
  }

  function hasChanges(form) {
    return Array.from(form.elements).some((field) => isEditable(field) && isChanged(field));
  }

  function markField(field) {
    const changed = isChanged(field);
    field.toggleAttribute("data-changed", changed);
    Array.from(field.labels || []).forEach((label) => label.toggleAttribute("data-changed", changed));
  }

  function noChangesHint(form) {
    let hint = form.querySelector(".no-changes");
    if (hint === null) {
      hint = document.createElement("small");
      hint.className = "no-changes";
      hint.textContent = NO_CHANGES;
      const buttons = form.querySelectorAll('button[type="submit"]');
      buttons[buttons.length - 1].after(hint);
    }
    return hint;
  }

  function updateSaveButton(form) {
    if (!form.hasAttribute("data-track-changes")) {
      return;
    }
    const ready = form.hasAttribute("data-unsaved") || hasChanges(form);
    form.querySelectorAll('button[type="submit"]').forEach((button) => {
      button.disabled = !ready;
    });
    noChangesHint(form).hidden = ready;
  }

  // `root` may itself be the form, as when htmx inserts an edit form.
  function setUp(root) {
    const forms = Array.from(root.querySelectorAll("form[data-track-changes]"));
    if (root.matches("form[data-track-changes]")) {
      forms.push(root);
    }
    forms.forEach(updateSaveButton);
  }

  function onEdit(event) {
    const field = event.target;
    if (!isEditable(field) || field.form === null) {
      return;
    }
    markField(field);
    updateSaveButton(field.form);
  }

  let leavingBySaving = false;

  document.addEventListener("input", onEdit);
  document.addEventListener("change", onEdit);
  document.addEventListener("submit", () => {
    leavingBySaving = true;
  });
  // A form sent by htmx does not leave the page.
  document.addEventListener("htmx:afterRequest", () => {
    leavingBySaving = false;
  });
  window.addEventListener("pageshow", () => {
    leavingBySaving = false;
  });
  window.addEventListener("beforeunload", (event) => {
    const unsaved = Array.from(document.querySelectorAll("form[data-track-changes]")).some(hasChanges);
    if (unsaved && !leavingBySaving) {
      event.preventDefault();
    }
  });
  document.addEventListener("DOMContentLoaded", () => setUp(document));
  document.addEventListener("htmx:load", (event) => setUp(event.detail.elt));

  // A « Copier » button (`data-copy` names the field to copy); without
  // JavaScript, the field stays selectable.
  document.addEventListener("click", (event) => {
    const button = event.target instanceof Element ? event.target.closest("[data-copy]") : null;
    const field = button && document.getElementById(button.dataset.copy);
    if (!field || !navigator.clipboard) {
      return;
    }
    navigator.clipboard.writeText(field.value).then(() => {
      button.textContent = "Copié";
    });
  });
})();
