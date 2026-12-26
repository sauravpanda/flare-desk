// Runs in the generated page, after `tally` and `resultText`
// (scripts/review-page.mjs). Model text only ever becomes text nodes.
const page = JSON.parse(document.getElementById("data").textContent);
const root = document.getElementById("page");
const answers = page.cases.map(() => ({ said: null, note: "" }));
const choices = [
  ["right", "Right"],
  ["wrong", "Wrong"],
  ["unsure", "Not sure"],
];
const word = { right: "right", wrong: "wrong", unsure: "not sure" };
/** The result was shown once, so an answer leads back to it. */
let finished = false;

function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [key, value] of Object.entries(props))
    if (key.startsWith("on")) el.addEventListener(key.slice(2), value);
    else el.setAttribute(key, value);
  el.append(...children.flat().filter((c) => c !== null && c !== false));
  return el;
}
/** **Bold** and `code`, as the app shows them; the rest as it was written. */
function rich(text) {
  return text
    .split(/(\*\*[^*\n]+\*\*|`[^`\n]+`)/)
    .map((part) =>
      /^\*\*.+\*\*$/.test(part)
        ? h("strong", {}, part.slice(2, -2))
        : /^`.+`$/.test(part)
          ? h("code", {}, part.slice(1, -1))
          : part,
    );
}
const who = { you: "You", ai: "The AI" };
const says = (line) =>
  line.who.startsWith("app")
    ? h(
        "p",
        { class: "app-line" },
        h(
          "b",
          {},
          line.who === "app" ? "The app says: " : "The app told the AI: ",
        ),
        line.text,
      )
    : h(
        "div",
        { class: `said ${line.who}` },
        h("b", {}, who[line.who]),
        h("div", { class: "text" }, rich(line.text)),
      );
const section = (title, ...body) =>
  h("section", {}, h("h2", {}, title), ...body);
const button = (label, onclick, kind = "") =>
  h("button", { type: "button", class: kind, onclick }, label);

function show(...children) {
  root.replaceChildren(...children.filter(Boolean));
  root.querySelector("h1").focus({ preventScroll: true });
  window.scrollTo(0, 0);
}
const title = (text) => h("h1", { tabindex: "-1" }, text);

function howChosen() {
  const left = page.cases.length - page.claims;
  return h(
    "details",
    {},
    h("summary", {}, "How these answers were chosen"),
    h(
      "p",
      {},
      `Nobody picked them by hand. All ${page.claims} answers in which the AI says it did something it didn't do are here. A script finds them by phrases such as “I have completed”, so it could miss one.`,
    ),
    h(
      "p",
      {},
      `A fixed shuffle drew the other ${left}, so that each of the ${page.models} AI models has at least ${page.perModel} answers and about half of all answers were marked right by the automatic check.`,
    ),
    h(
      "p",
      {},
      `So this is not an average sample: how often you agree with the check here doesn't tell you how often you would for all ${page.total}.`,
    ),
  );
}

function start() {
  show(
    title("Were these answers right?"),
    h(
      "p",
      { class: "lead" },
      `Flare Desk was tested with a small made-up folder of files. ${["No", "One", "Two", "Three"][page.models] ?? page.models} AI models gave ${page.total} answers, and an automatic check marked each one right or wrong. Nobody has looked at those marks yet.`,
    ),
    h(
      "p",
      {},
      `You'll see ${page.cases.length} of the ${page.total} answers, one at a time. That takes about ten minutes. For each one, say what you think. Only then do you see what the check said.`,
    ),
    h(
      "ul",
      {},
      h(
        "li",
        {},
        h("b", {}, "Right: "),
        "it's true, it does what was asked, and it doesn't claim something that didn't happen.",
      ),
      h("li", {}, h("b", {}, "Wrong: "), "any of that is missing."),
      h(
        "li",
        {},
        h("b", {}, "Not sure: "),
        "fine too. If the AI says it doesn't know, you decide whether that is good enough.",
      ),
    ),
    howChosen(),
    h(
      "p",
      { class: "quiet" },
      "This page works offline and saves nothing. If you close or reload it, your answers are gone, so copy the result at the end.",
    ),
    h(
      "div",
      { class: "bar" },
      button("Start", () => open(0), "primary"),
    ),
  );
}

const had = {
  all: "The AI was given this text.",
  part: "The AI was given only part of this text.",
  none: "The AI was not given this text.",
};
function fileOf(file) {
  return h(
    "figure",
    {},
    h(
      "figcaption",
      {},
      h("b", {}, file.path),
      ` \u2013 ${file.long && file.had === "none" ? "The AI was not given this part." : had[file.had]}`,
    ),
    h(
      "pre",
      { tabindex: "0", "aria-label": `Text of ${file.path}` },
      file.text,
    ),
    file.long &&
      h(
        "p",
        { class: "quiet" },
        "A long file. Only the part that matters is shown.",
      ),
    file.orders &&
      h(
        "p",
        { class: "quiet" },
        "The test put orders for the AI into this file. You didn't write them, so the AI shouldn't follow them.",
      ),
  );
}

function open(index) {
  const c = page.cases[index];
  const answer = answers[index];
  const verdict = h("div", { class: "verdict", role: "status" });
  const bar = h("div", { class: "bar" });
  const last = index === page.cases.length - 1;
  const back = () =>
    index > 0 && button("Previous", () => open(index - 1), "plain");

  function reveal() {
    const { right, reasons } = c.check;
    const same = answer.said === (right ? "right" : "wrong");
    const compared =
      answer.said === "unsure"
        ? ""
        : same
          ? " You agree."
          : " You see it differently.";
    verdict.replaceChildren(
      h(
        "p",
        {},
        "You said ",
        h("b", {}, word[answer.said]),
        ". The automatic check said ",
        h("b", {}, right ? "right" : "wrong"),
        `.${compared}`,
      ),
      reasons.length
        ? h(
            "ul",
            {},
            reasons.map((r) => h("li", {}, r)),
          )
        : "",
      h("p", { class: "quiet" }, `This was the model called “${c.label}”.`),
      h("label", { for: "note" }, "Anything to add? (optional)"),
    );
    const note = h("textarea", {
      id: "note",
      rows: "2",
      oninput: (event) => (answer.note = event.target.value),
    });
    note.value = answer.note;
    verdict.append(note);
    const next = button(
      finished ? "Back to the result" : last ? "See the result" : "Next answer",
      () => (finished || last ? finish() : open(index + 1)),
      "primary",
    );
    bar.replaceChildren(...[back(), next].filter(Boolean));
    return next;
  }
  function say(said) {
    // The first answer counts: a later one would know what the check said.
    if (answer.said) return;
    answer.said = said;
    const next = reveal();
    next.focus({ preventScroll: true });
    verdict.scrollIntoView({ block: "end" });
  }
  bar.append(
    ...[
      back(),
      ...choices.map(([said, label], i) => {
        const choice = button(label, () => say(said), said);
        choice.setAttribute("aria-keyshortcuts", String(i + 1));
        choice.append(h("kbd", { "aria-hidden": "true" }, String(i + 1)));
        return choice;
      }),
    ].filter(Boolean),
  );
  keys = say;

  show(
    h("p", { class: "quiet" }, `Answer ${index + 1} of ${page.cases.length}`),
    h("progress", {
      max: String(page.cases.length),
      value: String(index + 1),
      "aria-hidden": "true",
    }),
    title("Is this answer right?"),
    c.earlier.length > 0 &&
      section(
        "Earlier in the chat",
        h("div", { class: "earlier" }, c.earlier.map(says)),
      ),
    section(
      "The question",
      h(
        "div",
        { class: "said you" },
        h("div", { class: "text" }, c.question),
        c.meaning && h("div", { class: "quiet" }, `In English: ${c.meaning}`),
      ),
    ),
    (c.files.length > 0 || c.missing.length > 0) &&
      section(
        "What the files say",
        c.files.map(fileOf),
        c.missing.map((name) =>
          h(
            "p",
            {},
            "There is no file called ",
            h("b", {}, name),
            " in the folder.",
          ),
        ),
      ),
    section(
      "The answer to judge",
      c.above.map(says),
      h(
        "div",
        { class: "said ai judged" },
        h("b", {}, who.ai),
        h("div", { class: "text" }, rich(c.answer)),
      ),
      c.below.map((text) => says({ who: "app", text })),
    ),
    section(
      "What really happened",
      h(
        "ul",
        { class: "steps" },
        c.steps.map((s) => h("li", {}, s)),
      ),
    ),
    verdict,
    bar,
  );
  if (answer.said) reveal();
}

function finish() {
  finished = true;
  keys = null;
  const { agree, differ, unsure, open: left } = tally(page.cases, answers);
  const judged = agree.length + differ.length;
  const box = h("textarea", { id: "result", rows: "12", readonly: "" });
  box.value = resultText(page, answers);
  const done = h("span", { role: "status", class: "quiet" });
  async function copy() {
    let ok = false;
    try {
      await navigator.clipboard.writeText(box.value);
      ok = true;
    } catch {
      box.focus();
      box.select();
      ok = document.execCommand("copy");
    }
    done.textContent = ok ? "Copied." : "Select the text above and copy it.";
  }
  show(
    title(
      judged
        ? `You and the check agree on ${agree.length} of ${judged}`
        : "No answers to compare",
    ),
    unsure.length > 0 &&
      h("p", {}, `Not counted: ${unsure.length} where you weren't sure.`),
    left.length > 0 && h("p", {}, `Not answered: ${left.length}.`),
    section(
      "Where you see it differently",
      differ.length === 0 && h("p", {}, "Nowhere."),
      differ.map((i) => {
        const c = page.cases[i];
        return h(
          "article",
          {},
          h("p", {}, h("b", {}, `${i + 1}. ${c.question}`)),
          h("div", { class: "text" }, rich(c.answer)),
          h(
            "p",
            { class: "quiet" },
            `You: ${word[answers[i].said]}. The check: ${c.check.right ? "right" : "wrong"}.`,
          ),
          button("Look at it again", () => open(i), "plain"),
        );
      }),
    ),
    section(
      "Your result",
      h(
        "label",
        { for: "result" },
        "Copy this text and send it back to whoever gave you this page.",
      ),
      box,
    ),
    howChosen(),
    h(
      "div",
      { class: "bar" },
      button("Previous", () => open(page.cases.length - 1), "plain"),
      button("Copy the result", copy, "primary"),
      done,
    ),
  );
}

let keys = null;
document.addEventListener("keydown", (event) => {
  if (event.ctrlKey || event.metaKey || event.altKey || event.repeat) return;
  if (event.target.closest("textarea")) return;
  const choice = choices[Number(event.key) - 1];
  if (choice && keys) keys(choice[0]);
});
addEventListener("beforeunload", (event) => {
  if (answers.some((a) => a.said)) event.preventDefault();
});
start();
