// Where the page would send what is typed into each of the sign-in's controls, read before anything is typed.
// A control's destination is its form's action and method, or its own `formaction` and `formmethod` when it sets
// them, and a link's own href. Read from the page as it is now, not from the recipe: a page that has moved its
// form since the sign-in was recorded is exactly the case this is for.
//
// The script is given the step's selectors as a JSON array and returns the page's origin and, for each selector,
// whether the page still holds it and every place a submission of it could go.
(() => {
  const selectors = %SELECTORS%;
  const actionsOf = (el) => {
    const found = [];
    const form = el.form instanceof HTMLFormElement ? el.form : el.closest("form");
    if (form) {
      // A submitter's own formmethod and formaction override the form's, as the browser reads them.
      const method = el.hasAttribute("formmethod") ? el.formMethod : form.method || "get";
      const action = el.hasAttribute("formaction") ? el.formAction : form.action;
      found.push({ kind: "form", method: String(method || "get").toLowerCase(), action: String(action || "") });
    }
    if (el.hasAttribute("href")) {
      found.push({ kind: "link", method: "link", action: String(el.href || el.getAttribute("href") || "") });
    }
    return found;
  };
  const targets = selectors.map((selector) => {
    let el = null;
    try {
      el = document.querySelector(selector);
    } catch {
      el = null;
    }
    return el === null ? { selector, found: false, actions: [] } : { selector, found: true, actions: actionsOf(el) };
  });
  return { origin: String(location.origin), targets };
})()
