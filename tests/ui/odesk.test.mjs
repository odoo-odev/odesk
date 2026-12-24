// The interface in a real browser, Tauri replaced by stub.js: `npm run test:ui`.
// The functions given to `run` are executed in the page: they see app.js's own names, nothing of this file.
import assert from "node:assert/strict";
import { after, afterEach, before, beforeEach, describe, test } from "node:test";
import { openOdesk } from "./harness.mjs";

let odesk;
before(async () => (odesk = await openOdesk()));
after(() => odesk?.close());
beforeEach(() => odesk.load());
afterEach(async () => assert.deepEqual(await odesk.run(() => window.errs), [], "errors in the page"));

/** Puts `openChat()` in the page: a conversation shown as a chat, its agent ready. */
const withChat = () =>
  odesk.run(() => {
    window.openChat = (key) => {
      state.current = { key, session: { id: key, agent: "claude", cwd: "/h/x" }, draft: { cwd: "/h/x", dirs: [] } };
      const host = document.createElement("div");
      host.style.cssText = "position:fixed;inset:0;z-index:99;display:flex;flex-direction:column";
      $("#terms").append(host); // where conversations are: before Odesk's own boxes in the page
      const c = chatPanel(key, { el: host, term: { focus() {} }, key, unlisten: [] }, "/h/x");
      chatSetup(c, key, state.current);
      chats.set(key, c);
      if (!c.root.isConnected) host.append(c.root);
      return c;
    };
  });

const FENCE = "```";
const ANSWER = [
  "To push, see [the guide](https://example.com/guide):",
  `${FENCE}bash\ngit push -u origin x\n${FENCE}`,
  `${FENCE}js\nlet a = 1;\n${FENCE}`,
  `${FENCE}diff\n-old\n+new\n${FENCE}`,
].join("\n\n");

describe("start", () => {
  test("Odesk starts, with its window drawn", async () => {
    const shown = await odesk.run(() => document.body.innerText.trim().length);
    assert.ok(shown > 0);
  });
});

describe("page", () => {
  test("no two parts of the page have the same id", async () => {
    const twice = await odesk.run(async () => {
      const html = await (await fetch("/index.html")).text();
      const ids = [...new DOMParser().parseFromString(html, "text/html").querySelectorAll("[id]")].map((e) => e.id);
      return [...new Set(ids.filter((id, i) => ids.indexOf(id) !== i))];
    });
    assert.deepEqual(twice, []);
  });

  test("a line stands between the settings of a card", async () => {
    const without = await odesk.run(() => {
      const rows = [...document.querySelectorAll("#overlay .card > .field")].filter(
        (f) => f.parentElement.querySelector(".field") !== f,
      );
      if (rows.length < 20) return ["the settings were not found"];
      return rows
        .filter((f) => getComputedStyle(f).borderTopStyle !== "solid")
        .map((f) => f.textContent.trim().slice(0, 40));
    });
    assert.deepEqual(without, []);
  });

  test("a link never replaces Odesk's page: it opens in the browser", async () => {
    const seen = await odesk.run(() => {
      const box = document.body.appendChild(document.createElement("div"));
      const plain = box.appendChild(document.createElement("a"));
      plain.href = "https://example.com/plain";
      const svg = box.appendChild(document.createElementNS("http://www.w3.org/2000/svg", "svg"));
      const drawn = svg.appendChild(document.createElementNS("http://www.w3.org/2000/svg", "a"));
      drawn.setAttributeNS("http://www.w3.org/1999/xlink", "xlink:href", "https://example.com/drawn");
      const text = drawn.appendChild(document.createElementNS("http://www.w3.org/2000/svg", "text"));
      const other = box.appendChild(document.createElement("a"));
      other.href = "file:///etc/passwd";
      window.calls.length = 0;
      const fire = (target, type, button = 0) =>
        target.dispatchEvent(new MouseEvent(type, { bubbles: true, cancelable: true, button }));
      const followed = [fire(plain, "click"), fire(text, "click"), fire(plain, "auxclick", 1), fire(other, "click")];
      return { followed, opened: window.calls.filter(([cmd]) => cmd === "open_url").map(([, a]) => a.url) };
    });
    assert.deepEqual(seen, {
      followed: [false, false, false, false],
      opened: ["https://example.com/plain", "https://example.com/drawn", "https://example.com/plain"],
    });
  });
});

describe("translations", () => {
  test("English and French have the same texts, with the same variables", async () => {
    const odd = await odesk.run(() => {
      // The back end's own labels are in English already: only their French is here.
      const fromBackEnd = /^(cat|dbg\.sec|setup\.step)\./;
      // "{n}", not the "${MY_TOKEN}" of an example.
      const vars = (text) => [...new Set(text?.match(/\{[a-z]\w*\}/g))].sort().join();
      return [...new Set([...Object.keys(I18N.en), ...Object.keys(I18N.fr)])].filter((k) => {
        const [en, fr] = [I18N.en[k], I18N.fr[k]];
        if (en === undefined && fromBackEnd.test(k)) return false;
        return en === undefined || fr === undefined || vars(en) !== vars(fr);
      });
    });
    assert.deepEqual(odd, []);
  });

  test("every text the interface asks for exists", async () => {
    const missing = await odesk.run(async () => {
      const code = await (await fetch("/app.js")).text();
      const asked = [...code.matchAll(/\bT\(\s*"([^"]+)"\s*[,)]/g)].map((m) => m[1]);
      for (const [, key] of code.matchAll(/\btn\(\s*"([^"]+)"/g)) asked.push(`${key}_one`, `${key}_other`);
      const attrs = ["data-i18n", "data-i18n-title", "data-i18n-placeholder", "data-i18n-aria"];
      for (const attr of attrs)
        for (const e of document.querySelectorAll(`[${attr}]`)) asked.push(e.getAttribute(attr));
      return [...new Set(asked)].filter((k) => I18N.en[k] === undefined);
    });
    assert.deepEqual(missing, []);
  });
});

describe("chat", () => {
  beforeEach(withChat);

  test("a resumed answer looks as it did live", async () => {
    const [live, resumed] = await odesk.run((answer) => {
      const calls = [{ type: "tool_use", id: "t1", name: "Bash", input: { command: "ls" } }];
      const results = [{ type: "tool_result", tool_use_id: "t1", content: "a.txt" }];
      const live = openChat("live");
      const say = (event) => chatLine(live, JSON.stringify(event));
      say({ type: "assistant", message: { content: calls } });
      say({ type: "user", message: { content: results } });
      const delta = { type: "text_delta", text: answer };
      say({ type: "stream_event", event: { type: "content_block_delta", delta } });
      say({ type: "stream_event", event: { type: "content_block_stop" } });

      const resumed = openChat("resumed");
      chatDrawPast(resumed, [
        {
          user: false,
          blocks: [
            { tool: "Bash", summary: "ls", id: "t1", input: { command: "ls" } },
            { result: "t1", ok: true, output: "a.txt" },
            { text: answer },
          ],
        },
      ]);
      return [live, resumed].map((c) => ({
        text: $(".cv-text", c.col)?.innerHTML.replace(/ data-nodeid="\d+"/g, ""), // numbered per page
        steps: $$(".cv-step", c.col).map((step) => [step.className, step.textContent]),
      }));
    }, ANSWER);
    assert.ok(live.text);
    assert.equal(live.steps.length, 1);
    assert.deepEqual(resumed, live);
  });

  test("code blocks have their buttons, a command alone can be run, a diff has its colours", async () => {
    const drawn = await odesk.run((answer) => {
      const c = openChat("s1");
      chatDrawPast(c, [{ user: false, blocks: [{ text: answer }] }]);
      return {
        buttons: $$(".cv-code-tools", c.col).map((tools) => $$("button", tools).length),
        diff: $$(".cv-dl-add, .cv-dl-del", c.col).map((line) => line.textContent.trim()),
      };
    }, ANSWER);
    assert.deepEqual(drawn, { buttons: [2, 1, 1], diff: ["-old", "+new"] });
  });

  test("the pictures sent are shown again, or said to be there", async () => {
    const drawn = await odesk.run(() => {
      const c = openChat("s1");
      const image = `data:image/svg+xml;base64,${btoa('<svg xmlns="http://www.w3.org/2000/svg"/>')}`;
      chatDrawPast(c, [
        { user: true, blocks: [{ text: "Look" }, { image }] },
        { user: true, blocks: [{ image: "" }] },
      ]);
      return {
        messages: $$(".cv-me", c.col).length,
        shown: $$(".cv-me-pics img", c.col).length,
        said: $$(".cv-me-nopic", c.col).length,
      };
    });
    assert.deepEqual(drawn, { messages: 2, shown: 1, said: 1 });
  });

  test("a question left open can be answered, and nothing is sent by itself", async () => {
    const drawn = await odesk.run(() => {
      const c = openChat("s1");
      c.past = {};
      window.calls.length = 0;
      chatDrawPast(c, [{ user: false, blocks: [{ text: "Which one?\n\n- [1] First\n- [2] Second" }] }]);
      chatPrepared(c);
      return { question: c.qBox.innerText, sent: window.calls.filter(([cmd]) => cmd === "chat_send").length };
    });
    assert.match(drawn.question, /Which one\?[^]*First[^]*Second/);
    assert.equal(drawn.sent, 0);
  });

  test("an answer cannot hide the command Odesk asks about, nor run a script", async () => {
    const seen = await odesk.run(() => {
      const c = openChat("s1");
      const text = [
        '<div id="askCmd" class="overlay ask" style="display:none">x</div>',
        '<img src="x" onerror="window.ran = true">',
        "<script>window.ran = true</script>",
        "[link](javascript:window.ran=true)",
        '<svg width="900" height="900"><text>drawn</text></svg>',
        "<math><mi>drawn</mi></math>",
        '<p hidden data-ask="Allow">not shown</p>',
        "<details open><summary>More</summary>kept</details>",
      ].join("\n\n");
      chatDrawPast(c, [{ user: false, blocks: [{ text }] }]);
      askUser("Run it?", { title: "Run", ok: "Run", cancel: "Cancel", cmd: "rm -rf build" });
      const cmd = $("#askModal .ask-cmd");
      const contents = ".cv-text .toastui-editor-contents";
      return {
        shown: cmd.checkVisibility() && cmd.textContent,
        disguised: $$(`${contents} :is([id], [name], [style], .overlay)`, c.col).length,
        drawn: $$(`${contents} :is(svg, math, [hidden], [data-ask])`, c.col).length,
        kept: $$(`${contents} details[open] summary`, c.col).length,
        scripts: $$(`${contents} :is(script, [onerror], a[href^="javascript"])`, c.col).length,
        ran: window.ran === true,
      };
    });
    assert.deepEqual(seen, { shown: "rm -rf build", disguised: 0, drawn: 0, kept: 1, scripts: 0, ran: false });
  });

  test("the box asking about a command shows it, whatever else has its name in the page", async () => {
    const shown = await odesk.run(() => {
      const fake = document.createElement("div");
      fake.id = "askCmd";
      document.body.prepend(fake);
      askUser("Run it?", { title: "Run", ok: "Run", cancel: "Cancel", cmd: "rm -rf build" });
      const cmd = $("#askModal .ask-cmd");
      return cmd.checkVisibility() && cmd.textContent;
    });
    assert.equal(shown, "rm -rf build");
  });
});

describe("new conversation", () => {
  test("model, thinking and mode share one chip: the settings stay on one line", async () => {
    const seen = await odesk.run(async () => {
      state.prefs.chatView = true;
      openWizard("/h/x");
      renderWizard();
      const chip = () => $("#wizChips .chip-start");
      const tops = new Set($$("#wizChips .chip-btn").map((b) => b.offsetTop));
      chip().click();
      const menu = $$("#convMenu button").map((b) => $(".ml", b).textContent);
      $$("#convMenu button")[1].click();
      $$("#subMenu button")
        .find((b) => $(".ml", b).textContent === T("chat.effort_high"))
        .click();
      const high = T("chat.effort_high");
      return { chips: $$("#wizChips .chip-btn").length, lines: tops.size, menu, label: chip().textContent, high };
    });
    assert.equal(seen.lines, 1);
    assert.deepEqual(seen.menu, ["Model", "Thinking", "Mode"]);
    assert.ok(seen.label.startsWith(`Default model · ${seen.high}`), seen.label);
    assert.equal(seen.chips, 3);
  });
});

describe("command history", () => {
  test("what a command printed is shown, never written on the disk", async () => {
    const seen = await odesk.run(() => {
      const old = { at: 1, title: "Old", command: "old", ok: true, output: "old-secret" };
      localStorage.setItem(HIST_KEY, JSON.stringify([old]));
      forgetStoredOutputs();
      logRun({ title: "Fix", command: "fix", cwd: "/", ok: true, output: "new-secret" });
      renderActivity();
      return { stored: localStorage.getItem(HIST_KEY), shown: $$("#histList .hr-out").map((e) => e.textContent) };
    });
    assert.doesNotMatch(seen.stored, /secret/);
    assert.match(seen.stored, /"old"/);
    assert.equal(seen.shown[0], "new-secret");
    assert.doesNotMatch(seen.shown[1], /secret/);
  });
});

describe("network", () => {
  test("a browser's own sites are refused without a question, any other is asked", async () => {
    const seen = await odesk.run(async () => {
      const session = { id: "n1", cwd: "/h/x", profile: "" };
      const hosts = ["firefox.settings.services.mozilla.com", "update.googleapis.com", "example.com"];
      window.calls.length = 0;
      hosts.forEach((host, id) => onNetEvent({ payload: { session, message: { type: "ask", id, host } } }));
      return {
        answered: window.calls.filter(([cmd]) => cmd === "net_answer").map(([, a]) => [a.id, a.decision]),
        asked: [...net.asks.values()].map((ask) => ask.host),
      };
    });
    assert.deepEqual(seen, {
      answered: [
        [0, "deny"],
        [1, "deny"],
      ],
      asked: ["example.com"],
    });
  });
});

describe("side panels", () => {
  test("New conversation has none; Git comes back with the conversation", async () => {
    const seen = await odesk.run(async () => {
      state.current = {
        key: "k",
        session: { id: "k", agent: "claude", cwd: "/h/x" },
        draft: { cwd: "/h/x", dirs: [] },
      };
      gitCache.set("/h/x", {
        branch: "main",
        head: "a",
        upstream: "o/main",
        ahead: 1,
        behind: 0,
        changes: 0,
        root: "/h/x",
      });
      wiz.active = false;
      const shown = () => [
        dockOpen(),
        filesDockOpen(),
        $("#gitBtn").disabled,
        $("#filesBtn").disabled,
        $("#quickPush").hidden,
      ];
      setDock(true);
      updateFilesButton();
      const before = shown();
      openWizard();
      const wizard = shown();
      const kept = state.prefs.gitDock;
      showCurrent();
      const back = shown();
      setFilesDock(true);
      openWizard();
      return { before, wizard, kept, back, files: shown() };
    });
    assert.deepEqual(seen.before, [true, false, false, false, false]);
    assert.deepEqual(seen.wizard, [false, false, true, true, true]);
    assert.equal(seen.kept, true);
    assert.deepEqual(seen.back, seen.before);
    assert.deepEqual(seen.files, [false, false, true, true, true]);
  });
});
