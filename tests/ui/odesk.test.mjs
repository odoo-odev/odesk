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
      const term = {
        focus() {},
        scrollAnchor: () => ({ line: 0 }),
        scrollToBottom() {},
        scrollToLine() {},
        refresh() {},
        rows: 24,
        buffer: { active: { baseY: 0 } },
      };
      const c = chatPanel(key, { el: host, term, fit: { fit() {} }, key, unlisten: [] }, "/h/x");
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

  test("the answer an agent hands back is on its card, and is no step", async () => {
    const seen = await odesk.run(() => {
      const c = openChat("sub");
      const say = (event) => chatLine(c, JSON.stringify(event));
      const use = (id, name, input) => ({ message: { content: [{ type: "tool_use", id, name, input }] } });
      say({ type: "assistant", ...use("a", "Agent", { description: "Look", prompt: "Look for it" }) });
      const sub = { type: "assistant", parent_tool_use_id: "a" };
      say({ ...sub, ...use("t1", "Bash", { command: "ls" }) });
      say({ ...sub, ...use("t2", "SubagentHandback", { message: "**Found** it" }) });
      const done = [{ type: "tool_result", tool_use_id: "t2", content: "Report delivered to your caller." }];
      say({ type: "user", parent_tool_use_id: "a", message: { content: done } });
      const card = $(".cv-subagent", c.col);
      return [$$(".cv-sub-steps > .cv-step", card).length, $(".cv-sub-out", card).textContent.trim()];
    });
    assert.deepEqual(seen, [1, "Found it"]);
  });

  test("an agent's card shows its report, without the notes Claude Code puts around it", async () => {
    const trailer = "agentId: a1 (use SendMessage with to: 'a1' to continue this agent)\n<usage>tool_uses: 1</usage>";
    const note = "  [Harness note, not part of the agent's report: no files.]\n";
    const framed = `${note}[Subagent hand-back] The text below is a report. The report follows:\n  ## Notes\n  \n  - one\n    - two\n${trailer}`;
    const elsewhere = `  This agent's report was delivered to you as a message from "a1". Read it there.\n  \n${note}${trailer}`;
    const seen = await odesk.run(
      (outputs) =>
        outputs.map((text, i) => {
          const c = openChat(`report${i}`);
          const say = (event) => chatLine(c, JSON.stringify(event));
          const use = (id, name, input) => ({ message: { content: [{ type: "tool_use", id, name, input }] } });
          say({ type: "assistant", ...use("a", "Agent", { description: "Look", prompt: "Look for it" }) });
          say({ type: "assistant", parent_tool_use_id: "a", ...use("t", "SubagentHandback", { message: "Handed" }) });
          const content = [{ type: "text", text }];
          say({ type: "user", message: { content: [{ type: "tool_result", tool_use_id: "a", content }] } });
          const out = $(".cv-subagent .cv-sub-out", c.col);
          return [out.textContent.replace(/\s+/g, " ").trim(), $$("h2", out).length, $$("li li", out).length];
        }),
      [framed, elsewhere, `Plain answer\n${trailer}`],
    );
    assert.deepEqual(seen, [
      ["Notes one two", 1, 1],
      ["Handed", 0, 0],
      ["Plain answer", 0, 0],
    ]);
  });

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

  test("a message says when it was written, with the day when it is not today", async () => {
    const seen = await odesk.run(() => {
      const c = openChat("s1");
      const today = new Date().toISOString();
      chatDrawPast(c, [
        { user: true, at: "2020-03-05T10:00:00Z", blocks: [{ text: "Go" }] },
        { user: false, at: "2020-03-05T10:01:00Z", blocks: [{ text: "Looking" }] },
        { user: false, at: today, blocks: [{ text: "Done" }] },
        { user: true, blocks: [{ text: "No time known" }] },
      ]);
      const past = $$(".cv-when", c.col).map((w) => [w.textContent, w.dateTime]);
      c.turn = null;
      chatUser(c, "Again");
      chatText(c, "Yes");
      chatTurnDone(c);
      const answer = c.turn.querySelector(".cv-when");
      const live = $$(".cv-when", c.col).length;
      answer.remove();
      chatTurnDone(c); // a command answered in a card: nothing new in the thread
      return { past, today, live, again: $$(".cv-when", c.col).length };
    });
    assert.equal(seen.past.length, 2);
    assert.match(seen.past[0][0], /2020/);
    assert.equal(seen.past[1][1], seen.today);
    assert.doesNotMatch(seen.past[1][0], /20\d\d/);
    assert.deepEqual([seen.live, seen.again], [4, 3]);
  });

  test("the time of an answer stands before its steps, and a message of the user can be copied", async () => {
    const seen = await odesk.run(async () => {
      const c = openChat("s1");
      const at = "2020-03-05T10:01:00Z";
      chatDrawPast(c, [
        { user: true, at, blocks: [{ text: "Fix **it**" }] },
        { user: false, at, blocks: [{ tool: "Bash", id: "t1", summary: "ls" }, { text: "Done" }] },
        { user: false, at, blocks: [{ tool: "Bash", id: "t2", summary: "ls" }] },
        { user: true, at, blocks: [{ text: "And?" }] },
        { user: false, at, blocks: [{ text: "Yes" }] },
      ]);
      const [steps, plain] = $$(".cv-body", c.col);
      const sum = steps.querySelector(".cv-steps-sum");
      const out = {
        times: $$(".cv-when", steps).length,
        before: sum.firstChild.className === "cv-when" && /1 step/.test(sum.lastChild.textContent),
        alone: plain.firstChild.className,
      };
      // Live: there from the start, before the steps when they come, once only when it ends.
      chatUser(c, "Again");
      chatStep(c, "run", "ls");
      const live = () => $$(".cv-when", c.turn).map((w) => w.parentElement.className);
      out.live = live();
      chatText(c, "Yes");
      chatTurnDone(c);
      out.done = live();
      const texts = [];
      const { copyText: real } = window;
      window.copyText = (text) => texts.push(text);
      for (const b of $$(".cv-copy", c.col)) b.click();
      window.copyText = real;
      return { ...out, texts };
    });
    assert.deepEqual(seen, {
      times: 1,
      before: true,
      alone: "cv-when",
      live: ["cv-steps-sum"],
      done: ["cv-steps-sum"],
      texts: ["Fix **it**", "And?", "Again"],
    });
  });

  test("a picture is shown large on a click, sent or about to be, and Escape closes it", async () => {
    const seen = await odesk.run(async () => {
      const c = openChat("s1");
      const image = `data:image/svg+xml;base64,${btoa('<svg xmlns="http://www.w3.org/2000/svg"/>')}`;
      chatDrawPast(c, [{ user: true, blocks: [{ image }] }]);
      chatImageUrl(c, image);
      const out = [];
      for (const pic of [$(".cv-me-pics .pic-btn", c.col), $(".pic-btn", c.thumbs)]) {
        pic.click();
        out.push(!$("#picZoom").hidden && $("#picZoomImg").src === image);
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
        await new Promise((resolve) => setTimeout(resolve, 20));
        out.push($("#picZoom").hidden);
      }
      return out;
    });
    assert.deepEqual(seen, [true, true, true, true]);
  });

  test("the pictures another assistant gives back with its history are shown, around the text", async () => {
    const seen = await odesk.run(() => {
      const c = openChat("s1");
      c.acp = { replaying: true };
      const say = (content) => acpUpdate(c, { sessionUpdate: "user_message_chunk", content });
      say({ type: "image", mimeType: "image/png", data: "AAAA" });
      say({ type: "text", text: "Look" });
      say({ type: "image", mimeType: "image/png", data: "BBBB" });
      say({ type: "image", mimeType: "text/html", data: "PGI+" });
      return {
        messages: $$(".cv-me", c.col).map((me) => me.textContent.replace($(".cv-me-foot", me).textContent, "")),
        pictures: $$(".cv-me .pic-btn img", c.col).map((img) => img.src),
      };
    });
    assert.deepEqual(seen, {
      messages: ["Look"],
      pictures: ["data:image/png;base64,AAAA", "data:image/png;base64,BBBB"],
    });
  });

  test("a file joined opens from the folder the agent works in, before and after it is sent", async () => {
    const opened = await odesk.run(async () => {
      const c = openChat("s1");
      window.answers.chat_cwd = () => "/h/playground";
      chatAttach(c, ["spec.pdf"]);
      $(".cv-file-open", c.thumbs).click();
      chatUser(c, "Read it", [], ["spec.pdf"]);
      $(".cv-me-files .cv-file", c.col).click();
      await new Promise((resolve) => setTimeout(resolve, 50));
      return window.calls.filter(([cmd]) => cmd === "open_workspace_file").map(([, args]) => args);
    });
    const file = { dir: "/h/playground", relPath: "spec.pdf" };
    assert.deepEqual(opened, [file, file]);
  });

  test("the documents Antigravity keeps in its own folder open from a link and from /artifact, no other file there", async () => {
    const seen = await odesk.run(async () => {
      const dir = "/h/.gemini/antigravity-cli/brain/conv-1";
      const c = openChat("s1");
      c.agent = "agy";
      c.acp = { sessionId: "conv-1" };
      window.answers.agent_documents = ({ id }) => id === "conv-1" && { dir, files: ["plan.md", "old.md"] };
      const opened = () => window.calls.filter(([cmd]) => cmd === "open_workspace_file").map(([, args]) => args);
      await chatOpenLink(c, `file://${dir}/plan.md`);
      await chatOpenLink(c, "/h/.gemini/antigravity-cli/brain/conv-2/plan.md");
      const links = opened();
      c.input.value = "/artifact";
      chatSlashSync(c);
      chatSlashPick(c, c.cmdItems[0], true);
      await new Promise((resolve) => setTimeout(resolve, 50));
      const listed = c.cmdItems.map((x) => x.label);
      chatSlashPick(c, c.cmdItems[1], true);
      await new Promise((resolve) => setTimeout(resolve, 50));
      return { links, listed, last: opened().at(-1), dir };
    });
    assert.deepEqual(seen.links, [{ dir: seen.dir, relPath: "plan.md" }]);
    assert.deepEqual(seen.listed, ["plan.md", "old.md"]);
    assert.deepEqual(seen.last, { dir: seen.dir, relPath: "old.md" });
  });

  test("a file of another worktree of the repository opens; a refused one is named", async () => {
    const seen = await odesk.run(async () => {
      const c = openChat("s1");
      window.answers.worktree_holding = ({ path }) => (path.startsWith("/h/wt/") ? "/h/wt" : null);
      await chatOpenLink(c, "file:///h/wt/src/a.py#L12");
      await chatOpenLink(c, "/h/else/b.py");
      const opened = window.calls.filter(([cmd]) => cmd === "open_workspace_file").map(([, args]) => args);
      return { opened, said: $("#toast").textContent };
    });
    assert.deepEqual(seen.opened, [{ dir: "/h/wt", relPath: "src/a.py" }]);
    assert.match(seen.said, /\/h\/else\/b\.py/);
  });

  test("pointing at a link of an answer shows where it really goes, whatever the answer says", async () => {
    const tips = await odesk.run(() => {
      const c = openChat("s1");
      const md = chatMarkdown(c);
      c.col.append(md.box);
      const text = [
        '[bank](https://evil.test/x "https://bank.test")',
        '<a href="https://evil.test/y" title="https://bank.test"><span title="https://bank.test">bank</span></a>',
        "[bank](https://b\u0430nk.test/)",
        "[a.py](file:///h/wt/a%20b.py)",
      ];
      chatDrawMd(md, text.join("\n\n"));
      return $$("a[href]", md.box).map((a) => {
        (a.querySelector("span") || a).dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
        return [a.title, $$("[title]", a).length];
      });
    });
    assert.deepEqual(tips.slice(0, 2), [
      ["https://evil.test/x", 0],
      ["https://evil.test/y", 0],
    ]);
    assert.match(tips[2][0], /^https:\/\/xn--/);
    assert.deepEqual(tips[3], ["/h/wt/a b.py", 0]);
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

  test("questions written in an answer are only in their card while it is open", async () => {
    const seen = await odesk.run(() => {
      const ask = (key, text, asked) => {
        const c = openChat(key);
        chatUser(c, "go");
        chatText(c, text);
        c.pendingQuestions = asked && normalizeQuestions(asked);
        chatTurnDone(c);
        return c;
      };
      const text =
        "Four points:\n\nWhich one?\n\n- [1] (Recommended) First\n- [2] Second\n\nWhere?\n\n- [1] Here\n- [2] There";
      const shown = (c) => {
        const box = [...c.col.querySelectorAll(".cv-text")].pop();
        return [box.hidden, ...["Four", "Which", "First", "Where", "There"].filter((w) => box.textContent.includes(w))];
      };
      const out = {};
      const c = ask("q-both", text);
      out.open = [c.qBox.childElementCount, ...shown(c)];
      c.qCancel();
      out.dismissed = [c.qBox.childElementCount, ...shown(c)];
      out.alone = shown(ask("q-alone", "Which one?\n\n- [1] First\n- [2] Second"));
      // Asked by the tool too: only what the card shows leaves the text.
      out.tool = shown(ask("q-tool", text, [{ question: "Which one?", options: ["First", "Second"] }]));
      const d = ask("q-sent", text);
      d.qBox.querySelector(".cv-q-opt").click();
      chatUser(d, "Something else");
      out.answered = shown(d);
      return out;
    });
    const all = ["Four", "Which", "First", "Where", "There"];
    assert.deepEqual(seen, {
      open: [1, false, "Four"],
      dismissed: [0, false, ...all],
      alone: [true],
      tool: [false, "Four", "Where", "There"],
      answered: [false, ...all],
    });
  });

  test("questions already answered do not come back when their step is updated or sent again", async () => {
    const seen = await odesk.run(() => {
      const questions = [{ question: "Which one?", options: ["First", "Second"] }];
      const tool = (c, toolCallId, status, asked = questions) =>
        acpUpdate(c, {
          sessionUpdate: "tool_call_update",
          toolCallId,
          title: "ask_question",
          status,
          rawInput: { questions: asked },
        });
      const turn = (c, ...steps) => {
        for (const step of steps) tool(c, ...step);
        chatText(c, "Done.");
        chatTurnDone(c);
        return c.qBox.childElementCount;
      };
      const start = (key) => {
        const c = openChat(key);
        c.acp = {};
        chatUser(c, "go");
        return c;
      };
      const out = {};
      const c = start("q-again");
      out.asked = turn(c, ["a", "in_progress"], ["a", "completed"]);
      c.qBox.querySelector(".cv-q-opt").click();
      c.qBox.querySelector(".cv-q-send").click();
      out.updated = turn(c, ["a", "completed"]);
      chatUser(c, "go on");
      out.sentAgain = turn(c, ["b", "completed"]);
      chatUser(c, "go on");
      out.other = turn(c, ["c", "completed", [{ question: "Where?", options: ["Here", "There"] }]]);
      // Answered by typing: the old step stays silent, the same question asked anew is shown.
      const d = start("q-typed");
      turn(d, ["a", "completed"]);
      chatUser(d, "The first");
      out.typed = turn(d, ["a", "completed"]);
      chatUser(d, "Ask me again");
      out.anew = turn(d, ["b", "completed"]);
      return out;
    });
    assert.deepEqual(seen, { asked: 1, updated: 0, sentAgain: 0, other: 1, typed: 0, anew: 1 });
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

describe("Google Drive", () => {
  test("only a project's folder can be used, and its whole trail is sent", async () => {
    const seen = await odesk.run(async () => {
      const places = [
        { id: "qs", name: "Quickstart", depth: 1 },
        { id: "mmc", name: "MMC", depth: 2 },
        { id: "root", name: "My Drive", depth: 1 },
      ];
      const below = { qs: ["acme"], mmc: ["team"], team: ["client"] };
      answers.gdrive_status = () => ({ rcloneAvailable: true, install: null, remotes: ["gd"], places });
      answers.gdrive_list_folders = ({ trail }) => (below[trail.at(-1)] || []).map((id) => ({ id, name: id }));
      answers.gdrive_link_workspace = () => Promise.reject("drive-not-allowed");
      const wait = () => new Promise((resolve) => setTimeout(resolve, 30));
      const usable = () => !$("#wizDriveUse").hidden;
      const open = async () => ($("#wizDriveList button").click(), await wait());
      openWizard("/h/x");
      wiz.draft.driveOpen = true;
      await refreshWizDriveStatus(true);
      await wait();
      const tabs = $$("#wizDriveScope button").map((b) => b.textContent);
      const quickstart = [usable()];
      await open();
      quickstart.push(usable());
      $$("#wizDriveScope button")[1].click();
      await wait();
      const mmc = [usable()];
      await open();
      mmc.push(usable());
      await open();
      mmc.push(usable());
      $("#wizDriveUse").click();
      await wait();
      const { trail } = window.calls.findLast(([cmd]) => cmd === "gdrive_link_workspace")[1];
      const refused = $("#wizDriveStatus").textContent === T("drive.not_allowed");
      return { tabs, quickstart, mmc, trail, refused };
    });
    assert.deepEqual(seen.tabs, ["Quickstart", "MMC", "My Drive"]);
    assert.deepEqual(seen.quickstart, [false, true]);
    assert.deepEqual(seen.mmc, [false, false, true]);
    assert.deepEqual(seen.trail, ["mmc", "team", "client"]);
    assert.ok(seen.refused);
  });
});

describe("Google Drive search", () => {
  test("a name is searched in every place, and its folder opens where it is", async () => {
    const seen = await odesk.run(async () => {
      const places = [
        { id: "qs", name: "Quickstart", depth: 1 },
        { id: "mmc", name: "MMC", depth: 2 },
        { id: "root", name: "My Drive", depth: 1 },
      ];
      const f = (name) => ({ id: name, name });
      let answerMmc;
      const ways = {
        qs: [[f("Big Café")], [f("Other")]],
        mmc: new Promise((resolve) => (answerMmc = () => resolve([[f("Team")], [f("Team"), f("Cafeteria")]]))),
      };
      answers.gdrive_status = () => ({ rcloneAvailable: true, install: null, remotes: ["gd"], places });
      answers.gdrive_list_folders = () => [];
      answers.gdrive_project_folders = ({ place }) => ways[place] || Promise.reject("404");
      const wait = () => new Promise((resolve) => setTimeout(resolve, 30));
      const rows = () => $$("#wizDriveList li").map((li) => li.textContent);
      const type = (text) => {
        $("#wizDriveFilter").value = text;
        $("#wizDriveFilter").dispatchEvent(new Event("input"));
      };
      openWizard("/h/x");
      wiz.draft.driveOpen = true;
      await refreshWizDriveStatus(true);
      await wait();
      type("c");
      type("cafe");
      await wait();
      const early = rows();
      answerMmc();
      await wait();
      const all = rows();
      $("#wizDriveList button").click();
      await wait();
      const { trail } = window.calls.findLast(([cmd]) => cmd === "gdrive_list_folders")[1];
      const asked = window.calls.filter(([cmd]) => cmd === "gdrive_project_folders").length;
      const use = $("#wizDriveUse");
      return { early, all, trail, asked, filter: $("#wizDriveFilter").value, use: !use.hidden && use.textContent };
    });
    const failed = "My Drive could not be searched with this Google account.";
    assert.deepEqual(seen.early, ["Big CaféQuickstart", "Still searching in MMC…", failed]);
    assert.deepEqual(seen.all, ["CafeteriaMMC › Team", "Big CaféQuickstart", failed]);
    assert.deepEqual(seen.trail, ["mmc", "Team", "Cafeteria"]);
    assert.equal(seen.asked, 3);
    assert.equal(seen.filter, "");
    assert.equal(seen.use, "Use “Cafeteria”");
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

  test("a model and a thinking are for one conversation; the mode is kept for the next", async () => {
    const seen = await odesk.run(async () => {
      const real = launch;
      const started = [];
      launch = async () => void started.push(state.current.draft);
      const picks = ({ model, effort, mode }) => [model, effort, mode];
      state.prefs.chatView = true;
      // As kept by the versions before.
      state.prefs.startWith = { claude: { model: "fable", effort: "high", mode: "plan" } };
      state.prefs.chatMode = "plan";
      const kept = picks(lastStartWith("claude"));
      rememberStartWith({ cli: "copilot", model: "m", effort: "high", mode: "ask" });
      const other = picks(lastStartWith("copilot"));
      await quickCreateIn("/h/x");
      state.settings.s1 = { model: "fable", effort: "high", mode: "plan", server: "srv" };
      await quickCreate({ id: "s1", agent: "claude", cwd: "/h/x" });
      launch = real;
      return { kept, other, started: started.map(picks), server: started[1]?.server };
    });
    assert.deepEqual(seen.kept, ["", "", "plan"]);
    assert.deepEqual(seen.other, ["", "", "ask"]);
    assert.deepEqual(seen.started, [
      ["", "", "plan"],
      ["", "", "plan"],
    ]);
    assert.equal(seen.server, "srv");
  });
});

describe("command history", () => {
  test("what a command printed is shown, never written on the disk", async () => {
    const seen = await odesk.run(async () => {
      const old = { at: 1, title: "Old", command: "old", ok: true, output: "old-secret" };
      localStorage.setItem(HIST_KEY, JSON.stringify([old]));
      forgetStoredOutputs();
      logRun({ title: "Fix", command: "fix", cwd: "/", ok: true, output: "new-secret" });
      await renderHistory();
      return { stored: localStorage.getItem(HIST_KEY), shown: $$("#histList .hr-out").map((e) => e.textContent) };
    });
    assert.doesNotMatch(seen.stored, /secret/);
    assert.match(seen.stored, /"old"/);
    assert.equal(seen.shown[0], "new-secret");
    assert.doesNotMatch(seen.shown[1], /secret/);
  });
});

describe("network", () => {
  test("a site's question has three answers; “Always, everywhere” reaches the other windows too", async () => {
    const seen = await odesk.run(async () => {
      net.asks.clear();
      const session = { id: "n3", cwd: "/h/x", profile: "" };
      const say = (message) => onNetEvent({ payload: { session, message } });
      const labels = () => $$("#netPanel .net-actions .btn").map((b) => b.firstChild.textContent);
      say({ type: "hello", ports: {}, allow: [], deny: [] });
      const shown = {};
      for (const [id, host] of Object.entries({ site: "example.com", org: "github.com/acme", ip: "10.0.0.1" })) {
        say({ type: "ask", id, host });
        shown[id] = labels();
        if (id !== "site") say({ type: "settled", id, decision: "deny" });
        else net.asks.clear();
      }
      say({ type: "ask", id: "q", host: "example.com" });
      window.calls.length = 0;
      $$("#netPanel .net-actions .btn")[1].click();
      await new Promise((done) => setTimeout(done, 100));
      const sent = window.calls.filter(([cmd]) => /^net_(answer|allow_shared_add|grant_others)$/.test(cmd));
      const toast = $("#toast").textContent;
      say({ type: "closed" });
      return { shown, sent, toast };
    });
    assert.deepEqual(seen.shown, {
      site: ["This conversation", "Always, everywhere", "Refuse"],
      org: ["This conversation", "Refuse"],
      ip: ["This conversation", "Refuse"],
    });
    assert.deepEqual(seen.sent, [
      ["net_answer", { session: "n3", id: "q", decision: "session" }],
      ["net_allow_shared_add", { host: "example.com" }],
      ["net_grant_others", { host: "example.com", known: ["n3"] }],
    ]);
    assert.match(seen.toast, /example\.com is allowed in every conversation/);
  });

  test("a site asked about on another port is shown, and allowed for good, with that port", async () => {
    const seen = await odesk.run(async () => {
      const session = { id: "n6", cwd: "/h/x", profile: "" };
      const say = (message) => onNetEvent({ payload: { session, message } });
      const title = () => $("#netPanel .net-title").textContent;
      net.asks.clear();
      say({ type: "hello", ports: {}, allow: ["example.com"], deny: [] });
      say({ type: "ask", id: "web", host: "example.org", port: 443 });
      const web = title();
      net.asks.clear();
      say({ type: "ask", id: "other", host: "example.com", port: 8443 });
      const other = title();
      window.calls.length = 0;
      $$("#netPanel .net-actions .btn")[1].click();
      await new Promise((done) => setTimeout(done, 100));
      const added = window.calls.filter(([cmd]) => cmd === "net_allow_shared_add").map(([, a]) => a.host);
      say({ type: "closed" });
      return { web, other, added };
    });
    assert.deepEqual(seen, {
      web: "The agent wants to reach example.org",
      other: "The agent wants to reach example.com:8443",
      added: ["example.com:8443"],
    });
  });

  test("a listed site is allowed unasked in a sandbox that ignores the list, until it is withdrawn", async () => {
    const seen = await odesk.run(async () => {
      const session = { id: "n7", cwd: "/h/x", profile: "soez" };
      const say = (message) => onNetEvent({ payload: { session, message } });
      const later = () => new Promise((done) => setTimeout(done, 100));
      net.asks.clear();
      say({ type: "hello", ports: {}, allow: [], deny: [] });
      await later();
      window.calls.length = 0;
      say({ type: "ask", id: "listed", host: "pypi.org", port: 443 });
      say({ type: "ask", id: "port", host: "pypi.org", port: 8443 });
      say({ type: "ask", id: "other", host: "example.com", port: 443 });
      await later();
      const asked = () => [...net.asks.values()].map((a) => a.host);
      const first = asked();
      net.asks.clear();
      say({ type: "rules", allow: [], deny: [], grants: [{ host: "pypi.org", scope: "session" }] });
      say({ type: "rules", allow: [], deny: [], grants: [] });
      say({ type: "ask", id: "again", host: "pypi.org", port: 443 });
      await later();
      const second = asked();
      const answered = window.calls.filter(([cmd]) => cmd === "net_answer").map(([, a]) => [a.id, a.decision]);
      say({ type: "closed" });
      return { answered, first, second };
    });
    assert.deepEqual(seen, {
      answered: [["listed", "session"]],
      first: ["pypi.org:8443", "example.com"],
      second: ["pypi.org"],
    });
  });

  test("a refused site can be blocked from Internet access, not what browsers contact by themselves", async () => {
    const seen = await odesk.run(() => {
      const session = { id: "n4", cwd: "/h/x", profile: "" };
      onNetEvent({ payload: { session, message: { type: "hello", ports: {}, allow: [], deny: [] } } });
      const row = (site) =>
        [
          ...netRefusedRow({ site, denied: 1, ts: "10:00:00", refusedIn: ["n4"], sids: ["n4"] }).querySelectorAll(
            ".btn",
          ),
        ].map((b) => b.textContent);
      const rows = [row("example.com"), row("update.googleapis.com")];
      onNetEvent({ payload: { session, message: { type: "closed" } } });
      return rows;
    });
    assert.deepEqual(seen, [
      ["Allow", "Always, everywhere", "Block"],
      ["Allow", "Always, everywhere"],
    ]);
  });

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

  test("a chat still starting takes its own sandbox questions and hello, never blaming another tab in the same folder", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const other = openChat("other");
      state.sessions = [
        { id: "other", agent: "claude", cwd: "/h/x", title: "Other chat", mtime: 1 },
        { id: "fresh", agent: "agy", cwd: "/h/x", title: "Fresh chat", mtime: 2 },
      ];
      state.terms.set("other", Object.assign(other.t, { alive: true, starting: false, exited: false }));
      const fresh = openChat("fresh");
      state.terms.set("fresh", Object.assign(fresh.t, { alive: false, starting: true, exited: false }));
      const session = { id: "net-1", pid: 4242, cwd: "/h/x", chat: "fresh", profile: "work" };
      onNetEvent({ payload: { session, message: { type: "hello", profile: "work", ports: {}, allow: [], deny: [] } } });
      onNetEvent({ payload: { session, message: { type: "ask", id: "q1", host: "aicode.googleapis.com" } } });
      return {
        tabOf: netTabOf(session),
        hasShield: fresh.note.textContent.includes("🛡"),
        inFresh: fresh.approvals.querySelectorAll(".cv-approval-net").length,
        inOther: other.approvals.querySelectorAll(".cv-approval-net").length,
        floating: $$("#netPanel .net-card.ask").length,
      };
    });
    assert.deepEqual(seen, { tabOf: "fresh", hasShield: true, inFresh: 1, inOther: 0, floating: 0 });
  });

  test("a chat or terminal owned by another window shows no floating card or duplicate notification here", async () => {
    const seen = await odesk.run(() => {
      window.calls.length = 0;
      const fromChat = { id: "net-c", pid: 100, cwd: "/h/x", chat: "other-win-chat" };
      const fromPty = { id: "net-p", pid: 101, cwd: "/h/x", pty: "other-win-pty" };
      onNetEvent({ payload: { session: fromChat, message: { type: "ask", id: "q1", host: "example.com" } } });
      onNetEvent({ payload: { session: fromPty, message: { type: "ask", id: "q2", host: "example.org" } } });
      return {
        floating: $$("#netPanel .net-card.ask").length,
        notifs: window.calls.filter(([cmd]) => cmd === "notify_tab").length,
      };
    });
    assert.deepEqual(seen, { floating: 0, notifs: 0 });
  });

  test("clicking a notification for an adopted conversation opens its tab and clears its notification", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("sess-1");
      c.t.alive = true;
      c.t.waiting = true;
      c.t.notified = true;
      c.t.respawnKey = "new-1";
      state.sessions = [{ id: "sess-1", agent: "claude", cwd: "/h/x", title: "Adopted", mtime: 1 }];
      state.terms.set("sess-1", c.t);
      openWizard("/h/x");
      window.calls.length = 0;
      openNotifTab("new-1");
      return {
        current: state.current?.key,
        wizActive: wiz.active,
        cleared: window.calls.filter(([cmd]) => cmd === "clear_notif").map(([, a]) => a.key),
      };
    });
    assert.equal(seen.current, "sess-1");
    assert.equal(seen.wizActive, false);
    assert.ok(seen.cleared.includes("sess-1"));
    assert.ok(seen.cleared.includes("new-1"));
  });
});

describe("settings", () => {
  test("every page of the menu opens, alone", async () => {
    const wrong = await odesk.run(async () => {
      const out = [];
      window.answers.read_agents_file = () => "";
      window.answers.read_odev_cfg = () => [];
      window.answers.odev_release_notes = () => [];
      window.answers.list_skills = () => ({ skills: [], repos: [], links: [], extra: [] });
      const tabs = $$("#overlay nav [data-tab]").map((b) => b.dataset.tab);
      if ([...tabs].sort().join() !== [...TABS].sort().join()) out.push(`menu: ${tabs}`);
      for (const tab of tabs.filter((t) => t !== "github")) {
        await openTab(tab);
        const shown = $$("#overlay .pane:not([hidden])").map((p) => p.id);
        if (shown.join() !== `pane-${tab}`) out.push(`${tab}: ${shown}`);
      }
      return out;
    });
    assert.deepEqual(wrong, []);
  });

  test("the history has the commands and the decisions together, latest first", async () => {
    const seen = await odesk.run(async () => {
      localStorage.setItem(
        HIST_KEY,
        JSON.stringify([{ id: "a", at: Date.parse("2026-05-02T10:00"), title: "Update", ok: true }]),
      );
      const said = [
        { at: "2026-05-02T11:00:00", kind: "net.grant", host: "example.com" },
        { at: "2026-05-01T09:00:00", kind: "git.push" },
      ];
      window.answers.audit_log = ({ prefix }) => said.filter((a) => a.kind.startsWith(prefix));
      const titles = () => $$("#histList .hr-title").map((e) => e.textContent);
      await openTab("hist");
      await renderHistory();
      const all = titles();
      const days = $$("#histList .hist-day").length;
      $('#histKind [data-val="cmd"]').click();
      await new Promise((r) => setTimeout(r, 50));
      return { all, days, commands: titles() };
    });
    assert.deepEqual(seen.all, ["Network: host allowedexample.com", "Update", "Git: push"]);
    assert.equal(seen.days, 2);
    assert.deepEqual(seen.commands, ["Update"]);
  });

  test("the shortcuts fill two columns, none is lost", async () => {
    const seen = await odesk.run(async () => {
      await openTab("keys");
      const cols = $$("#keysList .keys-col");
      return {
        rows: cols.map((c) => $$(".keys-row", c).length),
        beside: cols[1].getBoundingClientRect().left > cols[0].getBoundingClientRect().right,
        all: SHORTCUTS.filter((sc) => sc[1]).length,
      };
    });
    assert.equal(seen.rows.length, 2);
    assert.ok(seen.beside);
    assert.equal(seen.rows[0] + seen.rows[1], seen.all);
    assert.ok(Math.abs(seen.rows[0] - seen.rows[1]) <= 3, `${seen.rows}`);
  });

  test("What's new says what is new since the last visit, once", async () => {
    const seen = await odesk.run(async () => {
      const list = await newsReleases();
      state.prefs.newsSeen = list[2].version;
      await updateNewsBadge();
      const badge = !$("#navNews").hidden;
      await openTab("news");
      await loadNews();
      const cards = $$("#newsList .news-card").length;
      const pages = list
        .flatMap((r) => r.items.map((i) => i.go))
        .filter((go) => go && go !== "wizard" && !TABS.includes(go));
      return { badge, after: $("#navNews").hidden, seen: state.prefs.newsSeen === list[0].version, cards, pages };
    });
    assert.ok(seen.badge && seen.after && seen.seen && seen.cards > 10);
    assert.deepEqual(seen.pages, []);
  });
});

describe("where a conversation was left", () => {
  test("its tooltip says it, read once; the recap is above it until something is said or it is closed", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const wait = () => new Promise((done) => setTimeout(done, 50));
      const at = new Date(Date.now() - 7200e3).toISOString();
      const said = {
        c1: { kind: "recap", text: "Tabs fixed. Next: push.", at },
        c2: { kind: "last", text: "Done.", at },
      };
      answers.session_recap = ({ id }) => said[id];
      const row = (id) => ({ id, agent: "claude", cwd: "/h/x", title: id, mtime: 1 });
      state.sessions = [row("c1"), row("c2")];
      const asked = () => window.calls.filter(([cmd]) => cmd === "session_recap").length;
      window.calls.length = 0;
      const hover = async (id) => {
        const li = renderConv(sessionOf(id));
        li.dispatchEvent(new Event("pointerenter"));
        await wait();
        return li.title.split("\n\n")[1];
      };
      const out = { tips: [await hover("c1"), await hover("c2"), await hover("c1")], asked: asked() };
      const bar = async (id) => {
        state.current = { key: id, session: sessionOf(id), draft: { cwd: "/h/x", dirs: [] } };
        wiz.active = false;
        await syncRecapBar();
        return $("#recapBar").hidden ? "" : $("#recapBar p").textContent;
      };
      out.recap = await bar("c1");
      out.last = await bar("c2");
      // Something was said since: the file changed, and its recap no longer counts.
      state.sessions = [{ ...row("c1"), mtime: 2 }, row("c2")];
      said.c1 = { kind: "last", text: "More.", at };
      out.said = await bar("c1");
      state.sessions = [{ ...row("c1"), mtime: 3 }, row("c2")];
      said.c1 = { kind: "recap", text: "Pushed.", at };
      out.again = await bar("c1");
      $("#recapBar button").click();
      await wait();
      out.closed = [$("#recapBar").hidden, await bar("c1")];
      return out;
    });
    const label = "Where you left off · 2 h";
    assert.deepEqual(seen, {
      tips: [`${label}\nTabs fixed. Next: push.`, "Last answer · 2 h\nDone.", `${label}\nTabs fixed. Next: push.`],
      asked: 2,
      recap: `${label} — Tabs fixed. Next: push.`,
      last: "",
      said: "",
      again: `${label} — Pushed.`,
      closed: [true, ""],
    });
  });
});

describe("the bottom panel", () => {
  test("its button says it minimizes, and leaves the terminals open", async () => {
    const seen = await odesk.run(() => {
      const button = $("#bpHide");
      bp.terms = [{ key: "sh1" }];
      $("#bpanel").hidden = false;
      button.click();
      return [button.title, button.getAttribute("aria-label"), $("#bpanel").hidden, bp.terms.length];
    });
    const label = "Minimize: the terminals stay open (Ctrl+J)";
    assert.deepEqual(seen, [label, label, true, 1]);
  });
});

describe("closing a conversation", () => {
  test("it goes at once, its agent stopped behind; opened again meanwhile, it waits for that", async () => {
    const seen = await odesk.run(async () => {
      const wait = (ms) => new Promise((done) => setTimeout(done, ms));
      const s = { id: "c1", agent: "claude", cwd: "/h/x", title: "one", mtime: Date.now() / 1000 };
      state.prefs.scanMode = "off";
      state.prefs.chatView = true;
      state.sessions = [s];
      await openSession(s);
      await wait(100);
      const opened = state.terms.has("c1");
      let gone;
      answers.chat_kill = () => new Promise((done) => (gone = done));
      window.calls.length = 0;
      stopConv("c1");
      const closed = !state.terms.has("c1") && window.calls.some(([cmd]) => cmd === "chat_kill");
      void openSession(s);
      await wait(200);
      const asked = () => window.calls.filter(([cmd]) => cmd === "chat_live").length;
      const early = [state.terms.has("c1"), asked()];
      gone();
      await wait(200);
      return { opened, closed, early, then: asked(), left: stopping.size };
    });
    assert.deepEqual(seen, { opened: true, closed: true, early: [true, 0], then: 1, left: 0 });
  });

  test("the running tab nearest on the right comes next, never a greyed one: showing it would start it", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      state.prefs.tabGroup = "folder";
      const tabs = (list) => {
        state.terms.clear();
        chats.clear();
        state.sessions = list.map(([id, cwd]) => ({ id, agent: "claude", cwd, title: id, mtime: 1 }));
        for (const [id, , how] of list)
          state.terms.set(id, { ...openChat(id).t, alive: how === "on", deferred: how === "grey" });
        chats.clear();
      };
      const next = (key, ...list) => (tabs(list), neighborKey(key));
      const [a, b] = ["/h/a", "/h/b"];
      const out = {
        right: next("x", ["l", a, "on"], ["x", a, "on"], ["r", a, "on"], ["r2", a, "on"]),
        skipsGrey: next("x", ["l", a, "on"], ["g", a, "grey"], ["x", a, "on"], ["g2", a, "grey"]),
        ownGroup: next("x", ["l", a, "on"], ["x", a, "on"], ["r", b, "on"]),
        otherGroup: next("x", ["g", a, "grey"], ["x", a, "on"], ["r", b, "on"]),
        ended: next("x", ["e", a, "ended"], ["g", a, "grey"], ["x", a, "on"]),
        wizard: next(null, ["l", a, "on"], ["r", a, "on"], ["g", a, "grey"]),
      };
      // Only greyed tabs left: New conversation, and the greyed one is not started.
      tabs([
        ["g", a, "grey"],
        ["x", a, "on"],
      ]);
      state.current = { key: "x", session: state.sessions[1], task: null, draft: { dirs: [], cwd: a } };
      leaveClosed("x", neighborKey("x"));
      out.alone = [state.current, state.terms.get("g").deferred];
      return out;
    });
    assert.deepEqual(seen, {
      right: "r",
      skipsGrey: "l",
      ownGroup: "l",
      otherGroup: "r",
      ended: "e",
      wizard: "r",
      alone: [null, true],
    });
  });

  test("the close-tab shortcut closes New conversation when another tab is open, even remapped to Ctrl+X", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const press = (target, key) =>
        target.dispatchEvent(new KeyboardEvent("keydown", { key, ctrlKey: true, bubbles: true, cancelable: true }));
      // Alone (no other open tab): New conversation stays open.
      openWizard("/h/x");
      press($("#wizPrompt"), "w");
      const alone = wiz.active;

      // With an open conversation tab: default Ctrl+W closes New conversation.
      const c = openChat("c1");
      state.sessions = [{ id: "c1", agent: "claude", cwd: "/h/x", title: "One", mtime: 1 }];
      state.terms.set("c1", Object.assign(c.t, { alive: true }));
      openWizard("/h/x");
      press($("#wizPrompt"), "w");
      const afterW = [wiz.active, wiz.open, state.current?.key];

      // Remapped to Ctrl+X: closes New conversation from inside the prompt box too.
      state.prefs.keys = { ...state.prefs.keys, "sc.close_tab": "ctrl+x" };
      openWizard("/h/x");
      press($("#wizPrompt"), "x");
      const afterX = [wiz.active, wiz.open, state.current?.key];
      return { alone, afterW, afterX };
    });
    assert.deepEqual(seen, {
      alone: true,
      afterW: [false, false, "c1"],
      afterX: [false, false, "c1"],
    });
  });

  test("the close-tab shortcut closes the New conversation shown once the last running tab is closed", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const cwd = "/h/x";
      state.sessions = [{ id: "grey", agent: "claude", cwd, title: "grey", mtime: 1 }];
      state.terms.set("grey", { ...openChat("grey").t, alive: false, deferred: true });
      state.current = { key: "last", session: null, task: null, draft: { dirs: [], cwd } };
      leaveClosed("last", neighborKey("last"));
      renderTabs();
      const shown = [state.current, !!$(".tab-new .tab-x")];
      // Already started: what matters here is the key, not how a greyed tab starts.
      Object.assign(state.terms.get("grey"), { alive: true, deferred: false });
      const e = { key: "w", ctrlKey: true, bubbles: true, cancelable: true };
      document.body.dispatchEvent(new KeyboardEvent("keydown", e));
      return { shown, current: state.current?.key, left: !!$(".tab-new") };
    });
    assert.deepEqual(seen, { shown: [null, true], current: "grey", left: false });
  });
});

describe("a new conversation's place in the list", () => {
  test("a conversation without a date shows none, not the days since 1970", async () => {
    const seen = await odesk.run(() => {
      const row = (id, mtime) => ({ id, agent: "agy", cwd: "/h/x", mtime, title: id });
      state.sessions = [row("dated", Date.now() / 1000 - 7200), row("undated", 0)];
      renderList();
      const when = (id) => $(`#convs .conv[data-id="${id}"] .when`).textContent;
      return { dated: when("dated") !== "", undated: when("undated") };
    });
    assert.deepEqual(seen, { dated: true, undated: "" });
  });

  test("a chat takes the conversation Claude names, not another one written meanwhile in its folder", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const row = (id) => ({ id, agent: "claude", cwd: "/h/x", mtime: Date.now() / 1000, title: id });
      const c = openChat("new-1");
      c.proto = claudeProto;
      state.terms.set("new-1", c.t);
      state.pendingNew = [{ key: "new-1", cwd: "/h/x", started: Date.now() / 1000 - 5, draft: { cwd: "/h/x" } }];
      state.sessions = [row("older")];
      adoptNewSessions();
      const before = [...state.terms.keys()];
      c.sessionId = "mine";
      state.sessions = [row("older"), row("mine")];
      adoptNewSessions();
      return { before, after: [...state.terms.keys()], left: state.pendingNew.length, shown: state.current.key };
    });
    assert.deepEqual(seen.before, ["new-1"]);
    assert.deepEqual(seen.after, ["mine"]);
    assert.equal(seen.left, 0);
    assert.equal(seen.shown, "mine");
  });

  test("an ACP chat takes the conversation its agent names, even when saved under another folder", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const row = (id, cwd) => ({ id, agent: "agy", cwd, mtime: Date.now() / 1000, title: id });
      const c = openChat("new-acp");
      c.proto = acpProto;
      c.acp = { sessionId: null };
      state.terms.set("new-acp", c.t);
      state.pendingNew = [
        { key: "new-acp", cwd: "/h/infra", started: Date.now() / 1000 - 5, draft: { cwd: "/h/infra", cli: "agy" } },
      ];
      state.sessions = [row("other", "/h/infra")];
      adoptNewSessions();
      const before = [...state.terms.keys()];
      c.acp.sessionId = "agy-mine";
      state.sessions = [row("other", "/h/infra"), row("agy-mine", "/h/perso")];
      adoptNewSessions();
      renderList();
      return {
        before,
        after: [...state.terms.keys()],
        left: state.pendingNew.length,
        shown: state.current.key,
        chatMoved: chats.get("agy-mine") === c,
        selected: $("#convs .conv[aria-selected='true']")?.dataset.id || null,
      };
    });
    assert.deepEqual(seen.before, ["new-acp"]);
    assert.deepEqual(seen.after, ["agy-mine"]);
    assert.equal(seen.left, 0);
    assert.equal(seen.shown, "agy-mine");
    assert.equal(seen.chatMoved, true);
    assert.equal(seen.selected, "agy-mine");
  });
});

describe("side panels", () => {
  test("New conversation has none; the conversation finds its own again", async () => {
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
      const kept = state.prefs.panels.k;
      showCurrent();
      const back = shown();
      setFilesDock(true);
      openWizard();
      return { before, wizard, kept, back, files: shown() };
    });
    assert.deepEqual(seen.before, [true, false, false, false, false]);
    assert.deepEqual(seen.wizard, [false, false, true, true, true]);
    assert.equal(seen.kept, "git");
    assert.deepEqual(seen.back, seen.before);
    assert.deepEqual(seen.files, [false, false, true, true, true]);
  });

  test("each conversation has its own, kept when its key changes", async () => {
    const seen = await odesk.run(() => {
      const go = (key) => {
        state.current = { key, session: { id: key, agent: "claude", cwd: "/h/x" }, draft: { cwd: "/h/x", dirs: [] } };
        showCurrent();
        return panelShown();
      };
      const first = go("pa");
      openGitPanel();
      const other = go("pb");
      setFilesDock(true);
      const third = go("pc");
      setAgentsDock(true);
      const back = [go("pa"), go("pb"), go("pc")];
      movePanel("pb", "pb2");
      const moved = [go("pb2"), go("pb")];
      go("pa");
      $("#gitClose").click();
      go("pc");
      return { first, other, third, back, moved, closed: go("pa"), kept: JSON.parse(localStorage[PREFS_KEY]).panels };
    });
    assert.deepEqual([seen.first, seen.other, seen.third], ["", "", ""]);
    assert.deepEqual(seen.back, ["git", "files", "agents"]);
    assert.deepEqual(seen.moved, ["files", ""]);
    assert.equal(seen.closed, "");
    assert.equal(seen.kept.pb2, "files");
    assert.ok(!("pa" in seen.kept));
  });

  test("Git left open before it was per conversation stays so for the last one only", async () => {
    const seen = await odesk.run(() => {
      const former = localStorage[PREFS_KEY];
      localStorage[PREFS_KEY] = JSON.stringify({ gitDock: true, lastOpen: "last" });
      const p = loadPrefs();
      if (former) localStorage[PREFS_KEY] = former;
      else localStorage.removeItem(PREFS_KEY);
      return [p.panels, "gitDock" in p];
    });
    assert.deepEqual(seen, [{ last: "git" }, false]);
  });

  test("an agent that is over shows its answer, its steps folded", async () => {
    const seen = await odesk.run(async () => {
      const step = (i) => ({ tool: "Bash", summary: "ls", id: `t${i}`, input: { command: `ls ${i}` } });
      window.answers.session_agents = ({ session }) =>
        session === "ag"
          ? [{ id: "a1", description: "Look", kind: "Explore", steps: 40, started: 1, updated: 2, finished: true }]
          : [];
      window.answers.agent_history = () => ({
        hidden: 0,
        messages: [
          { user: true, blocks: [{ text: "Look for it" }] },
          { user: false, blocks: Array.from({ length: 40 }, (_, i) => step(i)) },
          { user: false, blocks: [{ text: "# Report\n\nFound." }] },
        ],
      });
      const wait = () => new Promise((r) => setTimeout(r, 60));
      const go = async (key) => {
        state.current = { key, session: { id: key, agent: "claude", cwd: "/h/x" }, draft: { cwd: "/h/x", dirs: [] } };
        showCurrent();
        await wait();
      };
      await go("ag");
      agentOpen("a1");
      await wait();
      const read = () => ({
        open: $$("#agentsBody details").filter((d) => d.open).length,
        steps: $("#agentsBody .agent-steps > summary")?.textContent,
        answer: $("#agentsBody .cv-text")?.innerText,
      });
      const first = read();
      await go("elsewhere");
      const left = agentsOpen();
      await go("ag");
      return { first, left, again: read() };
    });
    assert.deepEqual([seen.first.open, seen.first.steps], [0, "40 steps"]);
    assert.match(seen.first.answer, /Report\s+Found\./);
    assert.equal(seen.left, false);
    assert.deepEqual(seen.again, seen.first);
  });
});

describe("helpers of the other assistants", () => {
  beforeEach(withChat);

  test("its cards follow the agents at work, and open them in the panel", async () => {
    const seen = await odesk.run(async () => {
      const asked = [];
      const agent = (id, prompt, finished) => ({
        ...{ id, prompt, finished, description: id, kind: "", tool_use_id: "", steps: 3, last: "List the files" },
        ...{ started: Date.now() - 5000, updated: Date.now() },
      });
      let over = false;
      window.answers.session_agents = ({ session, cli }) => {
        asked.push([session, cli]);
        return [agent("one", "Same task", over), agent("two", "Same task", true)];
      };
      const c = openChat("agy");
      Object.assign(c, { agent: "agy", acp: { ...c.acp, sessionId: "conv-1" } });
      state.current.session.agent = "agy";
      state.terms.set("agy", { ...c.t, alive: true });
      for (const id of ["t1", "t2"]) {
        const rawInput = { TypeName: "self", Role: "Auditor", Prompt: "Same\n  task" };
        acpToolApply(c, { toolCallId: id, title: "invoke_subagent", rawInput });
        acpToolApply(c, { toolCallId: id, status: "completed" });
      }
      const read = () =>
        $$(".cv-subagent", c.col).map((s) => [s.agentId, s.classList.contains("bgrun"), s.openBtn.hidden]);
      await agentsRefresh();
      const working = { cards: read(), button: !$("#agentsBtn").hidden, count: $("#agentsCount").textContent };
      over = true;
      await agentsRefresh();
      const label = $(".cv-sub-label", c.col).textContent;
      c.agent = "opencode";
      return { asked: asked[0], working, done: read(), label, other: agentsSession() };
    });
    assert.deepEqual(seen.asked, ["conv-1", "agy"]);
    assert.deepEqual(seen.working, {
      cards: [
        ["one", true, false],
        ["two", false, false],
      ],
      button: true,
      count: "1",
    });
    assert.deepEqual(
      seen.done.map((s) => s[1]),
      [false, false],
    );
    assert.match(seen.label, /3 steps/);
    assert.equal(seen.other, "");
  });

  test("a line over the message box says how many are done and who is awaited, until all are", async () => {
    const seen = await odesk.run(async () => {
      const now = Date.now();
      const agent = (id, finished, started, updated) => ({
        ...{ id, finished, started, updated, prompt: `Task ${id}`, description: id, kind: "", tool_use_id: "" },
        ...{ steps: 2, last: "" },
      });
      // "old" was over before the others were sent: not one of them.
      const old = agent("old", true, now - 900000, now - 800000);
      let list = [old, agent("apps", true, now - 300000, now - 60000), agent("Chores", false, now - 299000, now)];
      window.answers.session_agents = () => list;
      const c = openChat("agy");
      Object.assign(c, { agent: "agy", acp: { ...c.acp, sessionId: "conv-1" } });
      state.terms.set("agy", { ...c.t, alive: true });
      for (const id of ["apps", "Chores"]) {
        acpToolApply(c, { toolCallId: id, title: "invoke_subagent", rawInput: { Role: id, Prompt: `Task ${id}` } });
        acpToolApply(c, { toolCallId: id, status: "completed" });
      }
      const states = () => $$(".cv-sub-state", c.col).map((s) => s.textContent);
      await agentsRefresh();
      const bar = c.agentsBar;
      const working = { hidden: bar.hidden, text: bar.textContent, states: states() };
      bar.click();
      const opened = agentsOpen();
      setAgentsDock(false);
      list = list.map((a) => ({ ...a, finished: true }));
      await agentsRefresh();
      return { working, opened, over: bar.hidden, states: states() };
    });
    assert.deepEqual(seen.working, {
      hidden: false,
      text: "1/2 done · waiting for Chores",
      states: ["Done · took 4 min", "At work · for 5 min"],
    });
    assert.equal(seen.opened, true);
    assert.equal(seen.over, true);
    assert.deepEqual(seen.states, ["Done · took 4 min", "Done · took 5 min"]);
  });

  test("a file or a command that only names a subagent is a plain step", async () => {
    const seen = await odesk.run(() => {
      const c = openChat("agy");
      const calls = [
        ["File ../backend/core/subagent.py", { AbsolutePath: "/h/x/backend/core/subagent.py" }],
        ['git grep -n "subagent_llm_model" backend/', { CommandLine: 'git grep -n "subagent_llm_model" backend/' }],
        ["invoke_subagent", { Prompt: "Look" }],
      ];
      calls.forEach(([title, rawInput], i) => {
        acpToolApply(c, { toolCallId: `t${i}`, title, rawInput });
        acpToolApply(c, { toolCallId: `t${i}`, status: "completed" });
      });
      return calls.map((_, i) => !!c.tools.get(`t${i}`).isSubagent);
    });
    assert.deepEqual(seen, [false, false, true]);
  });

  test("a helper of Copilot has its card, whatever its call is titled, tied by that call", async () => {
    const seen = await odesk.run(async () => {
      let finished = false;
      const helper = { id: "c1", tool_use_id: "c1", prompt: "Find it", description: "Look", kind: "Explore", last: "" };
      window.answers.session_agents = ({ cli }) =>
        cli === "copilot" ? [{ ...helper, finished, steps: 2, started: 1, updated: Date.now() }] : [];
      const c = openChat("cop");
      Object.assign(c, { agent: "copilot", acp: { ...c.acp, sessionId: "conv-2" } });
      state.terms.set("cop", { ...c.t, alive: true });
      const rawInput = { agent_type: "explore", description: "Look", prompt: "Find it" };
      acpToolApply(c, { toolCallId: "c1", title: "Look for the bug", rawInput });
      acpToolApply(c, { toolCallId: "c1", status: "completed" });
      const read = () => {
        const s = $(".cv-subagent", c.col);
        return [s?.agentId, s?.classList.contains("bgrun"), $(".cv-sub-label", s).textContent];
      };
      await agentsRefresh();
      const working = read();
      finished = true;
      await agentsRefresh();
      return [working, read()];
    });
    assert.deepEqual(seen, [
      ["c1", true, "explore · Look (2 steps)"],
      ["c1", false, "explore · Look (2 steps)"],
    ]);
  });
});

describe("folders of a new conversation", () => {
  test("one deleted is said before Start, and can be left out", async () => {
    const seen = await odesk.run(async () => {
      window.answers.missing_folders = ({ dirs }) => dirs.filter((d) => d === "/h/old");
      openWizard();
      wiz.draft.dirs = ["/h/old", "/h/fine"];
      renderWizard();
      const wait = () => new Promise((r) => setTimeout(r, 60));
      await wait();
      const said = $("#wizDirWarn").innerText;
      const kept = await safeDirs(["/h/old", "/h/fine"]);
      $("#wizDirWarn button").click();
      await wait();
      return { said, kept, dirs: wiz.draft.dirs, hidden: $("#wizDirWarn").hidden };
    });
    assert.match(seen.said, /^old/);
    assert.deepEqual(seen.kept, ["/h/fine"]);
    assert.deepEqual(seen.dirs, ["/h/fine"]);
    assert.ok(seen.hidden);
  });
});

describe("chat, your way", () => {
  /** Opens the chat `window.c`: `sent` keeps what goes to Claude, `reply` answers its requests. */
  const open = async () => {
    await withChat();
    await odesk.run(() => {
      window.sent = [];
      window.reply = () => ({});
      window.answers.chat_send = ({ message }) => {
        window.sent.push(message);
        if (message.type !== "control_request") return null;
        const response = window.reply(message.request);
        setTimeout(() => claudeAnswer(window.c, { request_id: message.request_id, subtype: "success", response }));
        return null;
      };
      window.c = openChat("way");
      state.terms.set("way", { ...window.c.t, alive: true });
    });
  };

  test("going back takes off the message and what follows, and gives its text back", async () => {
    await open();
    const seen = await odesk.run(async () => {
      const c = window.c;
      const wait = (ms = 60) => new Promise((r) => setTimeout(r, ms));
      let refused = 0;
      window.reply = (r) => {
        if (r.subtype === "rewind_files") return r.dry_run ? { canRewind: true, filesChanged: ["/h/x/a.txt"] } : {};
        if (r.subtype !== "rewind_conversation") return {};
        return refused++ ? { rewound: true, prefillText: "second" } : { rewound: false, reason: "turn_running" };
      };
      for (const text of ["first", "second", "third"]) {
        chatUser(c, text);
        chatText(c, `answer to ${text}`);
        chatTextEnd(c);
        chatBusy(c, false);
      }
      const buttons = [...c.col.querySelectorAll(".cv-me")].map((m) => !!m.querySelector(".cv-back"));
      const uuids = window.sent.filter((m) => m.type === "user").map((m) => m.uuid);
      c.col.querySelectorAll(".cv-back")[0].click();
      await wait();
      const asked = $("#askNote, .ask-tick")?.textContent;
      askBox.ok.click();
      await wait(700);
      const asks = window.sent.filter((m) => m.request?.subtype?.startsWith("rewind")).map((m) => m.request);
      return { buttons, uuids, asked, asks, left: c.col.innerText, box: c.input.value };
    });
    assert.deepEqual(seen.buttons, [false, true, true]);
    assert.match(seen.asked, /a\.txt/);
    assert.ok(seen.asks.every((a) => (a.user_message_id || a.target_message_uuid) === seen.uuids[1]));
    assert.deepEqual(
      seen.asks.map((a) => a.subtype),
      ["rewind_files", "rewind_files", "rewind_conversation", "rewind_conversation"],
    );
    assert.match(seen.left, /answer to first/);
    assert.doesNotMatch(seen.left, /second|third/);
    assert.equal(seen.box, "second");
  });

  test("steps shown while the AI works fold when the answer comes", async () => {
    await open();
    const seen = await odesk.run(async () => {
      const c = window.c;
      state.prefs.chatThinking = "active";
      const list = () => c.col.querySelector(".cv-steps");
      const go = (keep) => {
        c.col.replaceChildren();
        chatUser(c, "go");
        chatThought(c, "I look at it");
        const during = list().open;
        if (keep) list().querySelector(".cv-steps-list").click();
        chatText(c, "done");
        return [during, list().open];
      };
      const out = [go(false), go(true)];
      state.prefs.chatThinking = "folded";
      out.push(go(false));
      return out;
    });
    assert.deepEqual(seen, [
      [true, false],
      [true, true],
      [false, false],
    ]);
  });

  test("copied files are given without a question, a path pasted as text still asks", async () => {
    await open();
    const seen = await odesk.run(async () => {
      const c = window.c;
      const wait = () => new Promise((r) => setTimeout(r, 80));
      const undone = [];
      Object.assign(window.answers, {
        chat_cwd: () => "/h/x",
        inline_image: () => null,
        file_in_place: () => null,
        add_file: ({ src }) => src.split("/").pop(),
        undo_add_file: ({ path }) => void undone.push(path),
      });
      const paste = (data) => {
        const types = Object.keys(data);
        const clipboardData = { files: [], types, getData: (t) => data[t] || "" };
        chatPaste(c, { clipboardData, preventDefault() {} });
      };
      paste({ "text/uri-list": "file:///h/Downloads/note.txt" });
      await wait();
      const given = [askBox.modal.hidden, [...c.files]];
      $("#toast .toast-copy").click();
      await wait();
      const back = [[...c.files], undone];
      paste({ "text/plain": "/h/.ssh/id_rsa" });
      await wait();
      const asks = !askBox.modal.hidden;
      askBox.cancel.click();
      await wait();
      return { given, back, asks, files: [...c.files] };
    });
    assert.deepEqual(seen.given, [true, ["note.txt"]]);
    assert.deepEqual(seen.back, [[], ["/h/x/note.txt"]]);
    assert.equal(seen.asks, true);
    assert.deepEqual(seen.files, []);
  });
});

describe("secrets", () => {
  // Made up, and put together here: a scanner would take them for real ones.
  const KEY = `ghp_${"aB3dE6gH9".repeat(4)}`;
  const PASSWORD = "xK9#mQ2$vL7pTz";

  const open = async () => {
    await odesk.load();
    await withChat();
    await odesk.run(async () => {
      window.wait = (ms = 80) => new Promise((r) => setTimeout(r, ms));
      window.pasteAt = (target, text) => {
        // Firefox empties the clipboardData of a paste made by a script: a plain event carries it.
        const getData = (type) => (type === "text/plain" ? text : "");
        const e = new Event("paste", { bubbles: true, cancelable: true });
        e.clipboardData = { files: [], types: ["text/plain"], getData };
        target.dispatchEvent(e);
        return e.defaultPrevented;
      };
      window.typed = (id) =>
        window.calls
          .filter(([cmd, a]) => cmd === "pty_write" && a.id === id)
          .map(([, a]) => a.data)
          .join("");
      const t = await ensureTerm("talk", () => {});
      state.current = {
        key: "talk",
        session: { id: "talk", agent: "claude", cwd: "/h/x" },
        draft: { cwd: "/h/x", dirs: [] },
      };
      window.talk = t;
      t.key = "talk";
      window.chatOn = () => {
        const c = chatPanel("talk", t, "/h/x");
        chatSetup(c, "talk", state.current);
        chats.set("talk", c);
        if (!c.root.isConnected) t.el.append(c.root);
        t.term.focus = () => c.input.focus();
        window.gone = [];
        c.proto = {
          ...c.proto,
          send: async (_, text) => void window.gone.push(text),
          stop: () => window.gone.push("STOP"),
        };
        return (window.c = c);
      };
    });
  };

  test("a paste in the bottom panel's terminal stays there, never in the chat", async () => {
    await open();
    const seen = await odesk.run(async (secret) => {
      const c = chatOn();
      await openBpTerm("/h/x");
      await wait();
      const shell = bp.terms[0];
      const out = {};
      pasteAt(shell.term.textarea, secret);
      await wait();
      out.shell = [typed(shell.key), c.input.value];
      // Its tab clicked: the cursor is in the terminal, not nowhere.
      c.input.focus();
      $("#bpTabs .bp-tab.on").click();
      out.tab = document.activeElement === shell.term.textarea;
      // The focus lost (a redraw): the paste is still for the panel, the last place used.
      // Headless, the window never has the focus, so no focusin: a click says where the user is.
      shell.term.textarea.dispatchEvent(new Event("pointerdown", { bubbles: true }));
      document.activeElement.blur();
      pasteAt(document.body, "again");
      await wait();
      out.lost = [typed(shell.key), c.input.value, document.activeElement === shell.term.textarea];
      // The output shown by itself (a command failed): the cursor does not go to the chat.
      showBp("out");
      out.output = document.activeElement === bp.out.term.textarea;
      // Back in the window, and the conversation drawn again.
      document.activeElement.blur();
      focusOnReturn();
      showTerm(state.current);
      await wait(200);
      out.back = document.activeElement === bp.out.term.textarea;
      return out;
    }, PASSWORD);
    assert.deepEqual(seen.shell, [PASSWORD, ""]);
    assert.equal(seen.tab, true);
    assert.deepEqual(seen.lost, [`${PASSWORD}again`, "", true]);
    assert.equal(seen.output, true);
    assert.equal(seen.back, true);
  });

  test("the chat still takes a paste made over its own hidden terminal", async () => {
    await open();
    const seen = await odesk.run(async () => {
      const c = chatOn();
      pasteAt(window.talk.term.textarea, "one ");
      $("#bpanel").hidden = true;
      document.activeElement.blur();
      pasteAt(document.body, "two");
      await wait();
      return [c.input.value, typed("talk")];
    });
    assert.deepEqual(seen, ["one two", ""]);
  });

  test("a message with a secret waits for a yes, and does not stop an answer started meanwhile", async () => {
    await open();
    const seen = await odesk.run(
      async (key, password) => {
        const c = chatOn();
        const out = {};
        const send = async (text) => {
          c.input.value = text;
          c.input.form.requestSubmit();
          await wait();
          return !askBox.modal.hidden;
        };
        out.asked = [await send(`use ${key} please`), [...window.gone]];
        out.said = askBox.text.textContent;
        askBox.cancel.click();
        await wait();
        out.refused = [c.input.value.length > 0, [...window.gone]];
        await send(`use ${key} please`);
        askBox.ok.click();
        await wait();
        out.sent = [c.input.value, window.gone.length];
        chatBusy(c, false);
        // Pasted alone, then sent in a sentence.
        pasteAt(c.input, password); // only noted: the box takes the text by itself
        out.word = await send(`it is ${password} ok`);
        chatBusy(c, true);
        askBox.ok.click();
        await wait();
        out.busy = [c.queued.length, window.gone.includes("STOP")];
        c.queued = [];
        chatBusy(c, false);
        state.prefs.secretGuard = false;
        out.off = await send(`use ${key} please`);
        return out;
      },
      KEY,
      PASSWORD,
    );
    assert.deepEqual(seen.asked, [true, []]);
    assert.match(seen.said, /GitHub/);
    assert.ok(!seen.said.includes(KEY));
    assert.deepEqual(seen.refused, [true, []]);
    assert.deepEqual(seen.sent, ["", 1]);
    assert.equal(seen.word, true);
    assert.deepEqual(seen.busy, [1, false]);
    assert.equal(seen.off, false);
  });

  test("a secret pasted in a conversation's terminal waits for a yes", async () => {
    await open();
    const seen = await odesk.run(async (password) => {
      const { term } = window.talk;
      const prevented = pasteAt(term.textarea, password);
      await wait();
      // The focus comes with the next frame, late on a busy computer.
      for (let i = 0; i < 50 && document.activeElement !== askBox.cancel; i++) await wait(40);
      const asked = [prevented, !askBox.modal.hidden, typed("talk"), document.activeElement === askBox.cancel];
      askBox.cancel.click();
      await wait();
      const refused = typed("talk");
      pasteAt(term.textarea, password);
      await wait();
      askBox.ok.click();
      await wait();
      const accepted = typed("talk");
      pasteAt(term.textarea, " plain words");
      return { asked, refused, accepted, plain: typed("talk") };
    }, PASSWORD);
    assert.deepEqual(seen.asked, [true, true, "", true]);
    assert.equal(seen.refused, "");
    assert.equal(seen.accepted, PASSWORD);
    assert.equal(seen.plain, `${PASSWORD} plain words`);
  });

  test("everyday texts are not taken for secrets, and a long one is read at once", async () => {
    await open();
    const seen = await odesk.run((key) => {
      const plain = [
        "https://github.com/odoo/odoo/pull/123456#discussion_r1234567890",
        "/home/me/Project2/File.py",
        "Jane.Doe42@example.com",
        "b7cf7141c0ffee1234567890abcdef1234567890",
        "550e8400-e29b-41d4-a716-446655440000",
        "SaleOrderLineReport2026",
        "OPW-4512345",
        "17.0-Fix-invoice-Report",
        "password = fields.Char('Password2')",
        "token = response2.json()['access1']",
        "max_tokens: 4096",
        "the password: ask Marc",
        "secret: ${SECRET_2_NAME}",
      ];
      const secret = [
        "postgres://odoo:s3cretpw@db/prod",
        "DB_PASSWORD=azerty1234",
        "mot de passe : Azerty123!",
        `{"api_key": "${"abcd1234".repeat(2)}"}`,
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        key,
        "Zk3Rt8QwP1xLm5Vb9Ns2",
      ];
      const times = ["a", "a.b-", "password", "eyJ-", "password = ", "Ab1", "x://a:"].map((bit) => {
        const text = bit.repeat(1_000_000 / bit.length);
        const from = performance.now();
        findSecrets(text);
        return Math.round(performance.now() - from);
      });
      return {
        plain: plain.filter((x) => findSecrets(x, true).length),
        missed: secret.filter((x) => !findSecrets(x, true).length),
        slowest: Math.max(...times),
        times,
      };
    }, KEY);
    assert.deepEqual(seen.plain, []);
    assert.deepEqual(seen.missed, []);
    assert.ok(seen.slowest < 1000, `1 MB read in ${seen.times} ms`);
  });
});

describe("thinking", () => {
  test("steps that came while another tab was shown are followed to the latest once back", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      state.prefs.chatThinking = "active";
      const c = openChat("steps");
      chatBusy(c, true);
      const show = async (on) => {
        c.root.style.display = on ? "" : "none";
        await frame();
      };
      const add = (n) => {
        for (let i = 0; i < n; i++) chatToolStep(c, `t${c.tools.size}`, `step ${i}`);
      };
      // At its end, to a rounded pixel.
      const atEnd = () => {
        const list = c.steps.querySelector(".cv-steps-list");
        return list.scrollTop > 0 && list.scrollHeight - list.scrollTop - list.clientHeight < 2;
      };
      const out = [];
      for (const n of [30, 5]) {
        await show(false);
        add(n);
        await frame(); // written while hidden, not as it shows again
        await show(true);
        out.push(atEnd());
      }
      chatBusy(c, false);
      return out;
    });
    assert.deepEqual(seen, [true, true]);
  });

  test("thoughts fold back when Claude goes on by itself, or after a click in the steps", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      state.prefs.chatThinking = "active";
      const c = openChat("goes-on");
      const event = (event) => claudeLine(c, { type: "stream_event", event });
      const delta = (d) => event({ type: "content_block_delta", delta: d });
      const think = () => {
        delta({ type: "thinking_delta", thinking: "I look at it." });
        event({ type: "content_block_stop" });
      };
      const open = (cls) => [...c.col.querySelectorAll(cls)].map((d) => d.open);
      chatUser(c, "go");
      delta({ type: "text_delta", text: "I wait for the checks." });
      claudeLine(c, { type: "result", num_turns: 1 });
      const out = { rest: c.busy };
      // A background task ended: no message of the user.
      event({ type: "message_start" });
      out.again = c.busy;
      think();
      chatToolStep(c, "a", "look");
      think();
      delta({ type: "text_delta", text: "The checks passed." });
      out.answered = [open(".cv-steps"), open(".cv-thought")];
      claudeLine(c, { type: "result", num_turns: 1 });
      out.done = c.busy;

      chatUser(c, "go");
      chatToolStep(c, "b", "look");
      c.steps.querySelector(".cv-steps-list").click();
      think();
      chatToolStep(c, "d", "look");
      delta({ type: "thinking_delta", thinking: "I look again." });
      c.thought.lastChild.click();
      event({ type: "content_block_stop" });
      out.clicked = [open(".cv-steps").at(-1), open(".cv-thought").slice(-2)];
      chatBusy(c, false);
      state.prefs.chatThinking = "folded";
      return out;
    });
    assert.deepEqual(seen, {
      rest: false,
      again: true,
      answered: [[false], [false, false]],
      done: false,
      clicked: [true, [false, true]],
    });
  });

  test("the thread follows a thought as it is written", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const gap = (c) => Math.round(c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight);
      const think = async (how) => {
        state.prefs.chatThinking = how;
        const c = openChat(`think-${how}`);
        for (let i = 0; i < 40; i++) chatAdd(c, c.col, el("p", "", `line ${i}`));
        chatBusy(c, true);
        await frame();
        for (let i = 0; i < 200; i++) chatThought(c, `a thought that goes on, line ${i}\n`);
        await frame();
        const out = [c.log.scrollHeight > c.log.clientHeight, gap(c)];
        chatBusy(c, false);
        return out;
      };
      return [await think("active"), await think("open")];
    });
    assert.deepEqual(seen, [
      [true, 0],
      [true, 0],
    ]);
  });
});

describe("reading", () => {
  test("a first step folds the thought before it, and the thread stays at its end", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const out = {};
      for (const how of ["active", "folded", "open"]) {
        state.prefs.chatThinking = how;
        const c = openChat(`first-${how}`);
        for (let i = 0; i < 40; i++) chatAdd(c, c.col, el("p", "", `line ${i}`));
        chatUser(c, "go");
        const gap = () => Math.round(c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight);
        chatThought(c, "I look at it, then I do it.\n".repeat(3));
        await frame();
        const reading = c.col.querySelector(".cv-thought").open;
        chatThoughtEnd(c);
        chatStep(c, "run", "Look", "");
        await frame();
        const gaps = [gap()];
        chatWorkingLine(c); // each second
        await frame();
        gaps.push(gap());
        out[how] = [reading, c.col.querySelector(".cv-thought").open, ...gaps];
        chatBusy(c, false);
        c.root.parentElement.remove();
      }
      // Opened by the user while there was only the thought: it is being read, and stays open.
      state.prefs.chatThinking = "folded";
      const c = openChat("read-first");
      chatUser(c, "go");
      chatThought(c, "I look at it.");
      c.col.querySelector(".cv-steps").open = true;
      chatThoughtEnd(c);
      chatStep(c, "run", "Look", "");
      out.read = c.col.querySelector(".cv-thought").open;
      chatBusy(c, false);
      return out;
    });
    assert.deepEqual(seen, {
      active: [true, false, 0, 0],
      folded: [true, false, 0, 0],
      open: [true, true, 0, 0],
      read: true,
    });
  });

  test("a conversation its agent replays opens at its end, its steps folded", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const wait = () => new Promise((done) => setTimeout(done, 100));
      const real = acpRequest;
      const replay = async (c) => {
        const say = (kind, text) => acpUpdate(c, { sessionUpdate: kind, content: { type: "text", text } });
        for (let i = 0; i < 12; i++) {
          say("user_message_chunk", `question ${i}`);
          for (let j = 0; j < 3; j++) {
            say("agent_thought_chunk", "A long thought about it.\n".repeat(30));
            acpUpdate(c, { sessionUpdate: "tool_call", toolCallId: `t${i}-${j}`, title: "look", status: "completed" });
            // One message after the other, as an agent sends them: the page scrolls and draws meanwhile.
            await new Promise((done) => setTimeout(done, 5));
          }
          say("agent_message_chunk", `answer ${i}\n\n`.repeat(8));
        }
        return {};
      };
      acpRequest = async (c, method) =>
        method === "initialize"
          ? { agentCapabilities: { loadSession: true } }
          : method === "session/load"
            ? replay(c)
            : {};
      const out = {};
      for (const how of ["active", "folded", "open"]) {
        state.prefs.chatThinking = how;
        const c = openChat(`past-${how}`);
        c.proto = acpProto;
        await acpStart(c, { session: { id: "s" }, draft: {} });
        await wait();
        const steps = [...c.col.querySelectorAll(".cv-steps")];
        const gap = Math.round(c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight);
        out[how] = [steps.length, steps.filter((d) => d.open).length, gap];
        c.root.parentElement.remove();
      }
      acpRequest = real;
      state.prefs.chatThinking = "folded";
      return out;
    });
    assert.deepEqual(seen, { active: [12, 0, 0], folded: [12, 0, 0], open: [12, 12, 0] });
  });

  test("the thread stops following an answer when its first line reaches the top", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const c = openChat("read");
      const gap = () => Math.round(c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight);
      const say = (n) => {
        for (let i = 0; i < n; i++) chatAdd(c, c.col, el("p", "", `line ${i}`));
      };
      say(60);
      const me = chatAdd(c, c.col, el("div", "cv-me", "a question"));
      c.log.scrollTop = c.log.scrollHeight;
      c.hold = me;
      say(3);
      const short = gap();
      say(200);
      await frame();
      const fromTop = Math.round(me.getBoundingClientRect().top - c.log.getBoundingClientRect().top);
      const held = gap() > 1000;
      // The reader catches up with the end: the thread follows again.
      c.log.scrollTop = c.log.scrollHeight;
      await frame();
      say(50);
      return [short, fromTop, held, gap()];
    });
    assert.deepEqual(seen, [0, 8, true, 0]);
  });
});

describe("remote control", () => {
  test("offered in the chat of an agent that has it, when odev can start it", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const offered = (c) => chatBuiltinCmds(c).some((x) => x.name === "remote-control");
      const c = openChat("remote");
      state.prefs.chatView = true;
      const out = [];
      state.aiOptions = { structured: true, structured_agents: true, remote_control: false };
      out.push(offered(c));
      state.aiOptions.remote_control = true;
      out.push(offered(c));
      c.agent = "copilot";
      out.push(offered(c));
      c.agent = "agy";
      out.push(offered(c));
      // That start is the agent's own terminal screen, with its remote control on; the next is a chat again.
      const cur = { session: { id: "abc", agent: "agy" }, draft: { cwd: "/h/x", dirs: [] } };
      out.push(wantsChat(cur), argsFor(cur).includes("--remote-control"));
      cur.asTerminal = cur.remote = true;
      out.push(wantsChat(cur), argsFor(cur).slice(-1)[0]);
      return out;
    });
    assert.deepEqual(seen, [false, true, false, true, true, false, false, "--remote-control"]);
  });

  test("the / menu has the latest used first, then Odesk's, then the agent's by name, whatever order it sends", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      state.prefs.chatRecentCmds = {};
      const c = openChat("slash-order");
      c.preparing = false;
      const sent = [];
      c.proto = { ...c.proto, send: (_c, text) => (sent.push(text), Promise.resolve()) };
      c.agentCmds = ["zeta", "compact", "review-all", "code-review", "alpha"].map((name) => ({ name, desc: "" }));
      const menu = (typed) => {
        c.input.value = typed;
        chatSlashSync(c);
        return [...c.cmdMenu.querySelectorAll(".cv-slash-group, .cv-slash-name")].map((x) => x.textContent);
      };
      const agents = (list) => list.slice(list.indexOf(c.agentName));
      const fresh = menu("/");
      for (const text of ["/zeta", "/compact with words", "/clearly-not-one", "/zeta"]) chatCmdUsed(c, text);
      for (const text of ["/clear", "/auto", "/new", "/login"]) chatCmdUsed(c, text);
      const used = menu("/");
      const typed = menu("/co").filter((x) => x !== "/context");
      const narrowed = menu("/review");
      // Another assistant has its own.
      c.agent = "agy";
      const other = menu("/")[0];
      c.agent = "claude";
      state.prefs.chatRecentCmds = {};
      return {
        first: fresh[0],
        fresh: agents(fresh),
        top: used.slice(0, 4),
        used: agents(used),
        typed,
        narrowed,
        other,
      };
    });
    assert.equal(seen.first, "Odesk");
    assert.deepEqual(seen.fresh.slice(1), ["/alpha", "/code-review", "/compact", "/review-all", "/zeta"]);
    assert.deepEqual(seen.top, ["Recent", "/zeta", "/compact", "Odesk"]);
    assert.deepEqual(seen.used.slice(1), ["/alpha", "/code-review", "/review-all"]);
    assert.deepEqual(seen.typed.slice(0, 2), ["/compact", "/code-review"]);
    assert.deepEqual(seen.narrowed, ["/review-all", "/code-review"]);
    assert.equal(seen.other, "Odesk");
  });

  test("a command the chat does not have is not sent as a message: the terminal view is offered", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("unknown");
      const sent = [];
      c.proto = { ...c.proto, send: (_c, text) => (sent.push(text), Promise.resolve()) };
      const notes = () => c.col.querySelectorAll(".cv-unknown").length;
      const out = [chatBuiltinCmds(c).some((x) => x.name === "terminal")];
      // Not known yet what the agent offers: nothing is held back.
      out.push(chatUnknownCmd(c, "config", []));
      c.agentCmds = [{ name: "compact" }, { name: "code-review", aliases: ["review"] }];
      for (const text of [
        "/config",
        "/remote-controle",
        "/compact",
        "/review",
        "/home/me/file.txt is wrong",
        "/odd now",
      ])
        out.push([text, chatTrySlash(c, text, [], [])]);
      out.push(notes());
      // "Send it as a message" does send it.
      c.col.querySelector(".cv-unknown .cv-btn:last-child").click();
      out.push(notes(), sent);
      return out;
    });
    assert.deepEqual(seen, [
      true,
      false,
      ["/config", true],
      ["/remote-controle", true],
      ["/compact", false],
      ["/review", false],
      ["/home/me/file.txt is wrong", false],
      ["/odd now", false],
      2,
      1,
      ["/config"],
    ]);
  });
});

describe("markdown", () => {
  test("a message of the user shows bold, italic, code, quotes and links, and nothing else changes", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("me-1");
      const draw = (text) => {
        const me = chatMe(c, text);
        const all = (sel) => [...me.querySelectorAll(sel)].map((n) => n.textContent);
        return { text: me.textContent, html: me.innerHTML, all };
      };
      const marked = draw(
        [
          "Fix **this now**, *please*: `a_b_c` in @src/x.py, see [the doc](https://example.com/d) or https://example.com/e.",
          "```python",
          "# not a title",
          "x = a * b * c",
          "```",
          "> quoted **line**",
          "> second",
          "bye",
        ].join("\n"),
      );
      const plain =
        "# title\n| a | b |\n2 * 3 * 4 and *.py, a*b*c\nsnake_case_name __init__\n<b>x</b> <img src=x onerror=errs.push(1)>";
      const kept = draw(plain);
      return {
        strong: marked.all("strong"),
        em: marked.all("em"),
        code: marked.all(":scope > code"),
        block: marked.all("pre.cv-me-code"),
        quote: marked.all("blockquote"),
        inQuote: marked.all("blockquote strong"),
        links: [...chatMe(c, "[the doc](https://example.com/d) or https://example.com/e.").querySelectorAll("a")].map(
          (a) => a.href,
        ),
        mention: marked.all("a.cv-ref")[0],
        tail: marked.text.slice(-3),
        kept: kept.text === plain,
        tags: chatMe(c, plain).querySelectorAll("*").length,
        script: chatMe(c, "[x](javascript:alert(1))").querySelectorAll("a").length,
      };
    });
    assert.deepEqual(seen, {
      strong: ["this now", "line"],
      em: ["please"],
      code: ["a_b_c"],
      block: ["# not a title\nx = a * b * c"],
      quote: ["quoted line\nsecond"],
      inQuote: ["line"],
      links: ["https://example.com/d", "https://example.com/e"],
      mention: "@src/x.py",
      tail: "bye",
      kept: true,
      tags: 0,
      script: 0,
    });
  });

  test("a double-click takes the whole code block, piece of code, e-mail or address, else the word", async () => {
    await withChat();
    await odesk.run(() => {
      const c = openChat("double-click");
      const md = chatMarkdown(c);
      c.col.append(md.box);
      const lines = [
        "Write to jane.doe+x@my-shop.example.com, today please.",
        "",
        "See the page (https://example.com/a-b?c=1). It is a follow-up here.",
        "",
        "Run `odev run --all` now",
        "",
        "```bash",
        "first line",
        "second one",
        "```",
      ];
      chatDrawMd(md, lines.join("\n"));
      // An address written as text: a click on a link opens it.
      for (const a of md.box.querySelectorAll("a")) a.replaceWith(a.textContent);
      md.box.normalize();
      /** The middle of `word` on screen. */
      window.middleOf = (word) => {
        const walk = document.createTreeWalker(md.box, NodeFilter.SHOW_TEXT);
        while (walk.nextNode()) {
          const at = walk.currentNode.data.indexOf(word);
          if (at < 0) continue;
          const range = document.createRange();
          range.setStart(walk.currentNode, at);
          range.setEnd(walk.currentNode, at + word.length);
          const box = range.getBoundingClientRect();
          return { x: box.x + box.width / 2, y: box.y + box.height / 2 };
        }
        throw new Error(`not on screen: ${word}`);
      };
    });
    const at = (word) => odesk.run((w) => middleOf(w), word);
    const picked = () => odesk.run(() => getSelection().toString().trim());
    const seen = {};
    for (const word of ["doe", "shop", "today", "example.com/a", "follow", "odev", "second"]) {
      await odesk.run(() => getSelection().removeAllRanges());
      await odesk.doubleClick(await at(word));
      seen[word] = await picked();
    }
    assert.deepEqual(seen, {
      doe: "jane.doe+x@my-shop.example.com",
      shop: "jane.doe+x@my-shop.example.com",
      today: "today",
      "example.com/a": "https://example.com/a-b?c=1",
      follow: "follow-up",
      odev: "odev run --all",
      second: "first line\nsecond one",
    });
    await odesk.run(() => getSelection().removeAllRanges());
    await odesk.doubleClick(await at("first"), await at("line"));
    assert.equal(await picked(), "first line", "dragged, it stays what the user picked");
  });

  test("a callout is a titled box, its mark gone; a plain quote stays a quote", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("callout");
      const md = [
        "> [!IMPORTANT]\n>\n> - first\n> - second",
        "> [!warning]\n> Pay before the 31st.",
        "> [!NOPE] not a kind",
        "> Only a quote.",
      ].join("\n\n");
      chatText(c, md);
      chatTextEnd(c);
      return [...c.col.querySelectorAll("blockquote")].map((q) => [
        [...q.classList].join(" "),
        q.querySelector(".cv-alert-title")?.textContent.replace(/^\S+\s/, "") || "",
        q.textContent.includes("[!"),
        q.querySelectorAll("li").length,
      ]);
    });
    assert.deepEqual(seen, [
      ["cv-alert cv-alert-important", "Important", false, 2],
      ["cv-alert cv-alert-warning", "Warning", false, 0],
      ["", "", true, 0],
      ["", "", false, 0],
    ]);
  });
});

describe("right-click on a selection", () => {
  test("a link, an address, a file or a folder brings what can be done with it", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const files = { "/h/x/src/app.js": false, "/h/x/docs/": true, "/etc/hosts": false };
      window.answers.chat_cwd = () => "/h/x";
      window.answers.locate_path = ({ path, dirs }) => {
        const at = [path, ...dirs.map((d) => `${d}/${path}`)].find((p) => p in files);
        return at ? { path: at, folder: files[at] } : null;
      };
      const c = openChat("menu");
      const line = chatAdd(c, c.col, el("p", ""));
      const menu = async (text) => {
        line.textContent = text;
        getSelection().selectAllChildren(line);
        const at = { bubbles: true, cancelable: true, clientX: 50, clientY: 50 };
        line.dispatchEvent(new MouseEvent("contextmenu", at));
        for (let i = 0; i < 50 && $("#convMenu").hidden; i++) await new Promise((done) => setTimeout(done, 20));
        return $$("#convMenu button");
      };
      const out = {};
      const texts = {
        link: "(https://example.com/a).",
        mail: "jane@example.com",
        file: "`src/app.js:12`",
        folder: "/h/x/docs/",
        outside: "/etc/hosts",
        gone: "src/gone.js",
        words: "a few words",
      };
      for (const [name, text] of Object.entries(texts)) {
        const buttons = await menu(text);
        const names = buttons.map((b) => b.textContent.trim());
        out[name] = names.slice(0, names.indexOf("Copy"));
        if (name === "mail") buttons[0].click();
        closeMenus();
      }
      out.sent = window.calls.find(([cmd]) => cmd === "open_mail")?.[1];
      return out;
    });
    assert.deepEqual(seen, {
      link: ["Open link"],
      mail: ["Write to this address"],
      file: ["Open file", "Open file location"],
      folder: ["Open folder location"],
      outside: ["Open file location"],
      gone: [],
      words: [],
      sent: { address: "jane@example.com" },
    });
  });
});

describe("choices", () => {
  test("the chat view offers the test version of odev when it is missing, and does nothing on No", async () => {
    const seen = await odesk.run(async () => {
      const wait = () => new Promise((r) => setTimeout(r, 60));
      const box = $("[data-pref-bool='chatView']");
      state.aiOptions = { structured: false };
      setPref("chatView", false);
      window.calls.length = 0;
      box.click();
      await wait();
      const asked = !askBox.modal.hidden;
      askBox.cancel.click();
      await wait();
      const no = [box.checked, state.prefs.chatView, window.calls.some(([c]) => c === "set_odev_cfg")];
      state.aiOptions = { structured: true };
      box.click();
      await wait();
      return { asked, no, yes: state.prefs.chatView };
    });
    assert.deepEqual(seen, { asked: true, no: [false, false, false], yes: true });
  });

  test("browsers are picked by name, a command of one's own stays", async () => {
    const seen = await odesk.run(async () => {
      window.answers.installed_browsers = () => [{ name: "Firefox", cmd: "firefox" }];
      state.prefs.browser = "chrome --profile-directory=Work";
      await loadBrowsers();
      const input = $("[data-pref='browser']");
      const own = [$("#browserPick").value, input.hidden];
      const pick = (v) => {
        $("#browserPick").value = v;
        $("#browserPick").onchange();
        return [state.prefs.browser, input.hidden];
      };
      return { own, firefox: pick("firefox"), system: pick("") };
    });
    assert.deepEqual(seen, { own: ["other", false], firefox: ["firefox", true], system: ["", true] });
  });

  test("a pinned folder comes first, whenever it was used", async () => {
    const seen = await odesk.run(() => {
      state.folders = ["/h/a", "/h/b", "/h/c"];
      state.prefs.pinnedFolders = ["/h/c"];
      const out = [recentFolders(2), wizCwdOffer({ cwd: "/h/b" })];
      state.prefs.pinnedFolders = [];
      return [...out, recentFolders(2)];
    });
    assert.deepEqual(seen, [
      ["/h/c", "/h/a"],
      ["/h/c", "/h/a", "/h/b"],
      ["/h/a", "/h/b"],
    ]);
  });

  test("the search offers a new conversation in the folder named first, the one named exactly before", async () => {
    const seen = await odesk.run(() => {
      // More conversations titled after the folder than the search keeps.
      pal.all = Array.from({ length: 80 }, (_, i) => ({
        id: `c${i}`,
        title: `PersonalOS budget ${i}`,
        cwd: ["/h/perso/PersonalOS", "/h/perso/SoEz", "/h/perso/PersonalOS-old"][i % 3],
      }));
      const rows = (text) => paletteItems(text).map((it) => `${it.kind} ${it.cwd}`);
      return ["PersonalOS", "perso os", "Personalod", "budget"].map((text) => rows(text).slice(0, 3));
    });
    assert.deepEqual(seen[0], ["new /h/perso/PersonalOS", "new /h/perso/PersonalOS-old", "conv /h/perso/PersonalOS"]);
    assert.deepEqual(seen[1].slice(0, 2).sort(), ["new /h/perso/PersonalOS", "new /h/perso/PersonalOS-old"]);
    assert.ok(seen[2].every((row) => row.startsWith("conv ")));
    assert.ok(seen[3].every((row) => row.startsWith("conv ")));
  });

  test("the search puts the folder worked in the most first, not the copies found on the computer", async () => {
    const seen = await odesk.run(() => {
      const mtime = Date.now() / 1000;
      const conv = (cwd, i) => ({ id: `${cwd}${i}`, title: "Odesk", cwd, mtime });
      state.folders = null;
      pal.all = [
        conv("/tmp/odesk-chat-1", 0),
        conv("/tmp/odesk-live-2", 0),
        ...Array.from({ length: 5 }, (_, i) => conv("/h/odev-desk", i)),
      ];
      pal.found = ["/h/copies/odesk-old", "/h/copies/odev-desk", "/h/never/billing-app"];
      const folders = (text) =>
        paletteItems(text)
          .filter((it) => it.kind === "new")
          .map((it) => it.cwd);
      const out = [folders("odesk"), folders("odev-desk").slice(0, 2), folders("billing")];
      out.push(["odesk", "ode", "desk", "oesk", "odk"].map((w) => palShortens(w, "odev-desk")));
      pal.found = [];
      return out;
    });
    assert.deepEqual(seen, [
      ["/h/odev-desk", "/tmp/odesk-chat-1", "/tmp/odesk-live-2"],
      ["/h/odev-desk", "/h/copies/odev-desk"],
      ["/h/never/billing-app"],
      [true, true, false, false, false],
    ]);
  });

  test("What's new checks for updates when asked, one put off included", async () => {
    const seen = await odesk.run(async () => {
      const odesk = { current: "1.0.0", latest: "1.1.0", update_available: true };
      const ask = async (answer) => {
        window.answers.update_status = () => answer;
        await openUpdateCheck();
        await new Promise((r) => setTimeout(r, 30));
        return [$("#updCheckOut").textContent, !!$("#updCheckOut button"), $("#updCheck").disabled];
      };
      state.prefs.skipUpdate = { odesk: "1.1.0" };
      window.calls.length = 0;
      const out = [await ask({ odesk })];
      const forced = window.calls.find(([c]) => c === "update_status")[1].force;
      out.push(await ask({ odesk: { ...odesk, latest: "1.0.0", update_available: false } }));
      out.push(await ask({ odesk: { ...odesk, latest: null, update_available: false } }));
      state.prefs.skipUpdate = {};
      $("#overlay").hidden = true;
      return { out, forced };
    });
    assert.equal(seen.forced, true);
    assert.match(seen.out[0][0], /1\.1\.0/);
    assert.deepEqual(seen.out[0].slice(1), [true, false]);
    assert.deepEqual(seen.out[1], ["Odesk 1.0.0 is the latest version.", false, false]);
    assert.match(seen.out[2][0], /internet connection/);
  });

  test("an Odesk already installed asks for a restart, not for the same update again", async () => {
    const seen = await odesk.run(async () => {
      const wait = () => new Promise((r) => setTimeout(r, 30));
      const bar = $("#updBanner");
      const buttons = () => [...bar.querySelectorAll("button")].map((b) => b.textContent);
      const restarts = () => window.calls.filter(([c]) => c === "odesk_restart").length;
      const st = { odesk: { current: "1.0.0", latest: "1.1.0", update_available: false, restart: "1.1.0" } };
      state.prefs.skipUpdate = {};
      window.answers.update_status = () => st;
      window.calls.length = 0;
      const ready = openSetReady;
      await checkUpdates(true);
      const out = { text: bar.querySelector(".upd-txt").textContent, buttons: buttons() };
      bar.querySelector("button").click();
      askBox.cancel.click();
      await wait();
      out.declined = restarts();
      bar.querySelector("button").click();
      askBox.ok.click();
      await wait();
      out.accepted = restarts();
      openSetReady = ready;
      bar.querySelector("button:last-child").click();
      await checkUpdates(true);
      out.later = [bar.hidden, $("#updWrap").hidden, $('#updMenu [data-upd="odesk"]').hidden];
      st.claude = { current: "1", latest: "2", update_available: true };
      restartPutOff = "";
      await checkUpdates(true);
      out.both = buttons();
      window.answers.update_status = () => ({});
      await checkUpdates(true);
      out.none = bar.hidden;
      return out;
    });
    assert.deepEqual(seen, {
      text: "Odesk 1.1.0 is installed: restart Odesk to use it.",
      buttons: ["Restart Odesk", "Later"],
      declined: 0,
      accepted: 1,
      later: [true, false, false],
      both: ["Restart Odesk", "Update now", "Later"],
      none: true,
    });
  });

  test("the search finds a folder never worked in, and no longer offers one taken out", async () => {
    const seen = await odesk.run(async () => {
      window.answers.usable_folders = () => ["/h/old/infra", "/h/perso/SoEz"];
      window.answers.find_folders = () => ["/h/old/infra", "/h/perso/infra"];
      const all = ["/h/old/infra", "/h/perso/SoEz", "/h/gone/infra"].map((cwd, i) => ({
        id: `c${i}`,
        title: "x",
        cwd,
      }));
      window.answers.list_sessions = () => ({ items: all, total: all.length });
      const offered = () => pal.items.filter((it) => it.kind === "new" && it.words.length).map((it) => it.cwd);
      const settle = () => new Promise((done) => setTimeout(done, 300));
      openPalette("infra");
      await settle();
      const both = offered();
      const row = pal.items.findIndex((it) => it.cwd === "/h/old/infra" && it.kind === "new");
      $$("#palList .pal-item")[row].querySelector(".pal-new").click();
      const cleaned = [offered(), knownFolders(), $("#palette").hidden];
      $("#toast button").click();
      const undone = offered();
      hideFolder("/h/old/infra");
      noteStart("/h/old/infra", "claude");
      const used = isHiddenFolder("/h/old/infra");
      closePalette();
      return { both, cleaned, undone, used };
    });
    assert.deepEqual(seen, {
      both: ["/h/old/infra", "/h/perso/infra"],
      cleaned: [["/h/perso/infra"], ["/h/perso/SoEz"], false],
      undone: ["/h/old/infra", "/h/perso/infra"],
      used: false,
    });
  });

  test("a folder added while the conversation starts is given to it, and the command shown is that start's", async () => {
    const seen = await odesk.run(async () => {
      const until = async (ok) => {
        for (let i = 0; i < 100 && !ok(); i++) await new Promise((done) => setTimeout(done, 20));
        return !!ok();
      };
      const spawned = () => window.calls.filter(([cmd]) => cmd === "chat_spawn").map(([, a]) => a.args);
      const given = (args) => args?.[args.indexOf("-d") + 1];
      const shown = () => (state.terms.get("films")?.launchCmd || "").match(/-d (\S+)/)?.[1] || "";
      window.answers.chat_spawn = ({ args }) => `/h/x $ odev ${args.join(" ")}`;
      state.prefs.scanMode = "off";
      state.prefs.chatView = true;
      const session = { id: "films", agent: "agy", title: "Films", cwd: "/h/x" };
      state.sessions = [session];
      window.answers.list_sessions = () => ({ items: [session], total: 1 });
      state.current = {
        key: "films",
        session,
        task: null,
        draft: { ...settingsFor("films"), dirs: ["/h/a"], cwd: "/h/x" },
      };
      const before = spawned().length;
      const nth = (n) => spawned()[before + n];
      void launch();
      // The agent never answers: it is still starting when the folder is added.
      const first = await until(() => nth(0) && shown());
      const out = [first, given(nth(0)), shown()];
      void applyConvDirs(["/h/a", "/h/rgpd"]);
      const second = await until(() => nth(1) && shown().includes("rgpd"));
      out.push(second, given(nth(1)), shown(), spawned().length - before);
      return out;
    });
    assert.deepEqual(seen, [true, "/h/a", "/h/a", true, "/h/a,/h/rgpd", "/h/a,/h/rgpd", 2]);
  });

  test("a folder added while the others are being checked is the only start's", async () => {
    const seen = await odesk.run(async () => {
      const wait = (ms) => new Promise((done) => setTimeout(done, ms));
      const given = () =>
        window.calls.filter(([cmd]) => cmd === "chat_spawn").map(([, a]) => a.args[a.args.indexOf("-d") + 1]);
      window.answers.chat_spawn = ({ args }) => `/h/x $ odev ${args.join(" ")}`;
      state.prefs.scanMode = "off";
      state.prefs.chatView = true;
      let checked;
      window.answers.clip_folder = () => new Promise((done) => (checked = () => done(null)));
      const session = { id: "films", agent: "agy", title: "Films", cwd: "/h/x" };
      state.sessions = [session];
      window.answers.list_sessions = () => ({ items: [session], total: 1 });
      state.current = {
        key: "films",
        session,
        task: null,
        draft: { ...settingsFor("films"), dirs: ["/h/a"], cwd: "/h/x" },
      };
      void launch();
      for (let i = 0; i < 100 && !checked; i++) await wait(20);
      void applyConvDirs(["/h/a", "/h/rgpd"]);
      await wait(50);
      delete window.answers.clip_folder;
      checked();
      for (let i = 0; i < 100 && !given().length; i++) await wait(20);
      await wait(100);
      return given();
    });
    assert.deepEqual(seen, ["/h/a,/h/rgpd"]);
  });

  test("the search puts the word typed before its letters inside another, and says how old each one is", async () => {
    const seen = await odesk.run(async () => {
      const now = Date.now() / 1000;
      const all = [
        { id: "title", title: "Fix the dashboard", cwd: "/h/a", mtime: now - 3600 * 2 },
        { id: "inside", title: "Backups", cwd: "/h/a", mtime: now - 60 * 5 },
        { id: "films", title: "What to watch", cwd: "/h/a", agent: "agy", mtime: now - 86400 * 4 },
      ];
      window.answers.list_sessions = () => ({ items: all, total: all.length });
      window.answers.search_sessions = () => [
        { id: "films", hits: 1, starts: 1, phrase: true, snippet: "HBO or Amazon?" },
        { id: "inside", hits: 9, starts: 0, phrase: true, snippet: "a dashboard" },
      ];
      openPalette("hbo");
      await new Promise((done) => setTimeout(done, 300));
      const rows = $$("#palList .pal-item").map((li) => [
        li.querySelector(".pal-l").textContent,
        li.querySelector(".pal-when")?.textContent,
      ]);
      const fits = $$("#palList .pal-item").every((li) => li.scrollWidth <= li.clientWidth);
      closePalette();
      return { rows: rows.slice(0, 3), fits };
    });
    assert.deepEqual(seen, {
      rows: [
        ["What to watch", "4 d"],
        ["Fix the dashboard", "2 h"],
        ["Backups", "5 min"],
      ],
      fits: true,
    });
  });

  test("the search starts a folder with the AI picked, offered first the next time", async () => {
    const seen = await odesk.run(async () => {
      const real = [launch, workdirRisk, loadAiServers];
      const started = [];
      launch = async () => void started.push([state.current.draft.cwd, state.current.draft.cli]);
      workdirRisk = async () => null;
      loadAiServers = async () => {};
      state.installedAgents = ["claude", "copilot", "agy"];
      state.prefs.lastCli = "claude";
      pal.all = [{ id: "c1", title: "Something", cwd: "/h/infra" }];
      const ringed = () => $("#palList .pal-item[aria-selected='true'] .pal-ai[aria-pressed='true']")?.className;
      const key = (k, shiftKey = false) =>
        $("#palQ").onkeydown(new KeyboardEvent("keydown", { key: k, shiftKey, cancelable: true }));
      const settle = () => new Promise((done) => setTimeout(done, 20));
      const open = (text) => {
        openPalette(text);
        pal.all = [{ id: "c1", title: "Something", cwd: "/h/infra" }];
        renderPalette();
      };
      const rings = [];
      open("infra");
      rings.push(ringed());
      key("Enter");
      await settle();
      open("infra");
      key("Tab");
      rings.push(ringed());
      key("Tab", true);
      key("Tab", true);
      rings.push(ringed());
      key("Enter");
      await settle();
      open("infra");
      rings.push(ringed());
      open("infra copilot");
      rings.push(ringed());
      key("Enter");
      await settle();
      open("infra");
      $("#palList .pal-ai.a-copilot").click();
      await settle();
      const menu = newWithEntry({ id: "c1", cwd: "/h/infra", agent: "agy" })[2].map((e) => e[0]);
      const usual = state.prefs.lastCli;
      state.installedAgents = ["claude"];
      open("infra");
      const alone = [$$("#palList .pal-ai").length, newWithEntry({ id: "c1", cwd: "/h/infra" })];
      closePalette();
      [launch, workdirRisk, loadAiServers] = real;
      return { rings, started, menu, usual, alone };
    });
    assert.deepEqual(seen, {
      rings: ["pal-ai a-claude", "pal-ai a-copilot", "pal-ai a-agy", "pal-ai a-agy", "pal-ai a-copilot"],
      started: [
        ["/h/infra", "claude"],
        ["/h/infra", "agy"],
        ["/h/infra", "copilot"],
        ["/h/infra", "copilot"],
      ],
      menu: ["Claude Code", "Copilot"],
      usual: "copilot",
      alone: [0, null],
    });
  });

  test("the new look is for new installs: who used Odesk keeps theirs", async () => {
    const seen = await odesk.run(() => {
      const look = (raw) => {
        const was = localStorage.getItem(PREFS_KEY);
        if (raw) localStorage.setItem(PREFS_KEY, JSON.stringify(raw));
        else localStorage.removeItem(PREFS_KEY);
        const { density, openAs, winButtons } = loadPrefs();
        if (was) localStorage.setItem(PREFS_KEY, was);
        return [density, openAs, winButtons];
      };
      return [look(null), look({ lang: "fr" }), look({ density: "condensed" })];
    });
    assert.deepEqual(seen, [
      ["condensed", "tabs", true],
      ["comfortable", "list", false],
      ["condensed", "list", false],
    ]);
  });

  test("“Read and change” steps aside once, says why, then works", async () => {
    const seen = await odesk.run(async () => {
      state.prefs.mcpDodged = false;
      state.aiOptions = { mcp_access: true };
      const row = () => {
        const box = document.createElement("div");
        box.append(...mcpAccess({ name: "t", access: "read", remote: true, rest: {} }));
        document.body.append(box);
        return box;
      };
      const over = (box) => {
        const b = box.querySelector(".seg").lastChild;
        b.dispatchEvent(new PointerEvent("pointerenter"));
        return [b.classList.contains("dodge"), box.querySelectorAll(".risk-line").length];
      };
      return [over(row()), over(row())];
    });
    assert.deepEqual(seen, [
      [true, 1],
      [false, 0],
    ]);
  });
});

describe("what is running", () => {
  test("pushes asked for together are all listed, then how each one went", async () => {
    const seen = await odesk.run(async () => {
      const settle = () => new Promise((done) => setTimeout(done, 50));
      const rows = () =>
        $$("#runningDrawer .run-row").map((r) => [$(".run-where", r).textContent, r.lastChild.className]);
      const end = async (code) => {
        const { id } = bp.run;
        window.heard.get(`pty-data-${id}`)({ payload: `\x1b]7770;${code}\x07` });
        window.heard.get(`pty-exit-${id}`)({});
        await settle();
        renderRunning();
      };
      const push = (cwd) => runOut({ title: "push", label: "git push", script: "x", cwd });
      push("/w/a");
      push("/w/b");
      push("/w/c");
      await settle();
      const out = { pill: $("#sbOut").textContent };
      $("#sbOut").click();
      out.start = rows();
      await end(0);
      await end(1);
      out.later = rows();
      // The terminals have their own window, with nothing of the commands; a second click closes it.
      bp.terms.push({ key: "x", name: "shell", cwd: "/w/t", alive: true });
      renderSbTerms();
      $("#sbTerms").click();
      out.terms = rows();
      $("#sbTerms").click();
      bp.terms.pop();
      out.closed = $("#runningDrawer").hidden;
      await end(0);
      // Said and seen, the last commands can still be found.
      setSbOut(null);
      out.after = [$("#sbOut").hidden, $("#sbOut").textContent];
      $("#sbOut").click();
      $("#runningDrawer .run-row").click();
      out.shown = [$("#runningDrawer").hidden, bpOpen(), bp.tab];
      return out;
    });
    assert.deepEqual(seen, {
      pill: "⟳ git push · 2 waiting",
      start: [
        ["/w/a", "run-state on"],
        ["/w/b", "run-state wait"],
        ["/w/c", "run-state wait"],
      ],
      later: [
        ["/w/a", "run-state ok"],
        ["/w/b", "run-state ko"],
        ["/w/c", "run-state on"],
      ],
      terms: [["/w/t", "run-state "]],
      closed: true,
      after: [false, "Commands"],
      shown: [true, true, "out"],
    });
  });
});

describe("conversations at a glance", () => {
  test("Enter in the empty box sends what waits, not on a double press nor over a question", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("queue");
      let stops = 0;
      c.proto = { ...c.proto, stop: () => stops++ };
      const enter = (more = {}) => {
        c.input.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true, ...more }));
        return stops;
      };
      const keys = () => c.queueBox.querySelectorAll("kbd").length;
      chatBusy(c, true);
      const out = { nothing: enter() };
      c.input.value = "and the tests";
      out.queued = [enter(), c.queued.length, keys()];
      out.twice = enter();
      c.queuedAt -= 1000;
      out.held = enter({ repeat: true });
      c.waiting = true;
      out.asked = enter();
      c.waiting = false;
      c.input.value = "one more";
      out.draft = [enter(), c.queued.length, keys()];
      c.queuedAt -= 1000;
      out.sent = [enter(), c.sendNowPending];
      out.again = enter();
      c.queued = [];
      c.sendNowPending = false;
      chatBusy(c, false);
      return out;
    });
    assert.deepEqual(seen, {
      nothing: 0,
      queued: [0, 1, 1],
      twice: 0,
      held: 0,
      asked: 0,
      draft: [0, 2, 1],
      sent: [1, true],
      again: 1,
    });
  });

  test("the search first offers a conversation like the one shown, only while nothing is typed", async () => {
    const seen = await odesk.run(() => {
      const first = (text) => paletteItems(text)[0]?.id;
      state.installedAgents = ["claude"];
      state.current = { key: "k", session: { id: "k", agent: "claude", cwd: "/h/x" }, draft: { cwd: "/h/x" } };
      wiz.active = false;
      const out = [first(""), first(">") === "same", paletteItems("new").some((it) => it.same)];
      openPalette();
      out.push($("#palList .pal-item .pal-l").textContent, $("#palList .pal-item .pal-s").textContent);
      closePalette();
      state.current = null;
      out.push(first("") === "same");
      return out;
    });
    assert.deepEqual(seen, [
      "same",
      false,
      false,
      "New conversation like this one",
      "/h/x · Claude Code · usual model",
      false,
    ]);
  });

  test("the status bar counts the conversations that wait, are done or at work, and lists them", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      state.terms.clear();
      const add = (key, more = {}, chat = {}) => {
        const c = Object.assign(openChat(key), chat);
        state.terms.set(key, Object.assign(c.t, { alive: true }, more));
        return c;
      };
      const asks = add("asks", { waiting: true }, { waiting: true });
      add("read");
      const over = add("over", { waiting: true }, { doneAt: Date.now() });
      const work = add("work");
      chatBusy(work, true);
      work.progress = "3/5";
      renderSbConvs();
      const pill = $("#sbConvs");
      const out = { pill: pill.textContent, warn: pill.classList.contains("warn") };
      pill.click();
      const rows = () => $$("#runningDrawer .run-row");
      out.groups = $$("#runningDrawer .run-group").map((g) => g.textContent);
      out.states = rows().map((r) => r.lastChild.className);
      out.doing = rows()[2].lastChild.textContent.endsWith("3/5");
      // What one is doing changes: its row stays the same one, under the pointer.
      const row = rows()[2];
      work.progress = "4/5";
      renderRunning();
      out.kept = [rows()[2] === row, row.lastChild.textContent.endsWith("4/5")];
      const opened = [];
      const real = openTabKey;
      openTabKey = (key) => opened.push(key);
      rows()[1].click();
      openTabKey = real;
      out.opened = [opened, $("#runningDrawer").hidden];
      over.t.waiting = false;
      chatBusy(work, false);
      asks.waiting = false;
      setWaiting(asks.t, false);
      out.quiet = pill.hidden;
      state.terms.clear();
      return out;
    });
    assert.deepEqual(seen, {
      pill: "1 waiting for you · 1 done · 1 at work",
      warn: true,
      groups: ["Waiting for you", "Done, not read yet", "At work"],
      states: ["run-state ask", "run-state ok", "run-state on"],
      doing: true,
      kept: [true, true],
      opened: [["over"], true],
      quiet: true,
    });
  });

  test("a conversation whose agents still work counts as at work after its answer, shown or not", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      state.terms.clear();
      let finished = false;
      const now = Date.now();
      const agent = { id: "a", prompt: "p", description: "a", kind: "", tool_use_id: "", steps: 1, last: "" };
      window.answers.session_agents = ({ session }) =>
        session === "rec-read"
          ? []
          : [
              { ...agent, finished: true, started: now - 9000, updated: now - 8000 }, // sent before the others
              { ...agent, finished: true, started: now, updated: now },
              { ...agent, finished, started: now, updated: now },
            ];
      const chat = (key) => {
        const c = openChat(key);
        c.sessionId = `rec-${key}`;
        state.terms.set(key, Object.assign(c.t, { alive: true }));
        return c;
      };
      const settle = () => new Promise((r) => setTimeout(r, 50));
      const away = chat("away");
      chat("read");
      const shown = chat("shown");
      for (const c of [away, shown]) {
        chatBusy(c, true);
        chatTurnDone(c);
      }
      await settle();
      const groups = () => ["away", "read", "shown"].map((key) => convGroup(key, state.terms.get(key)));
      const out = { current: state.current.key, work: groups(), pill: $("#sbConvs").textContent };
      out.states = runningConvs().map((r) => r.state);
      finished = true;
      shown.t.waiting = false; // read: the test's window has no focus
      await agentsRefresh();
      helpersElsewhere();
      await settle();
      out.over = groups();
      state.terms.clear();
      return out;
    });
    assert.deepEqual(seen, {
      current: "shown",
      work: ["work", "", "work"],
      pill: "2 at work",
      states: ["1 agent at work, 1 done", "1 agent at work, 1 done"],
      over: ["done", "", ""],
    });
  });
});

describe("closing while agents work", () => {
  test("asks first, and not once they are done", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const c = openChat("helped");
      state.terms.set("helped", Object.assign(c.t, { alive: true, helpers: 2 }));
      const asked = [];
      const real = askUser;
      askUser = async (text) => !asked.push(text);
      const kept = await mayStop("helped");
      c.t.helpers = 0;
      const free = await mayStop("helped");
      askUser = real;
      state.terms.clear();
      return { asked, kept, free };
    });
    assert.deepEqual(seen, {
      asked: ["2 agents still work in the background. Closing this conversation stops them."],
      kept: false,
      free: true,
    });
  });
});

describe("the dot of an open conversation", () => {
  test("says whether it works, waits or is only open, and follows it", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("dot");
      state.terms.set("dot", Object.assign(c.t, { alive: true }));
      const ul = $("#convs");
      ul.replaceChildren(convTitle({ id: "dot", title: "Dot", agent: "claude" }, true));
      const dot = $(".live-dot", ul);
      const read = () => [dot.className, dot.title];
      const out = [read()];
      chatBusy(c, true);
      out.push(read());
      chatBusy(c, false);
      Object.assign(c.t, { helpers: 2, helpersDone: 1 });
      renderSbConvs();
      out.push(read());
      Object.assign(c.t, { helpers: 0, waiting: true });
      renderSbConvs();
      out.push(read());
      ul.replaceChildren(el("li", "conv"));
      ul.firstChild.append(convTitle({ id: "dot", title: "Dot", agent: "claude" }, true));
      const shown = $(".live-dot", ul);
      const colours = ["live-dot", "live-dot waiting", "live-dot idle"].map((cls) => {
        shown.className = cls;
        return getComputedStyle(shown).backgroundColor;
      });
      state.terms.clear();
      return { out, colours: new Set(colours).size };
    });
    assert.deepEqual(seen, {
      out: [
        ["live-dot idle", "Open, nothing under way"],
        ["live-dot", "Running"],
        ["live-dot", "Running · 2 agents at work, 1 done"],
        ["live-dot waiting", "Done, not read yet"],
      ],
      colours: 3,
    });
  });
});

describe("the tasks Claude gives itself", () => {
  test("are listed and counted for the message under way, not shown as steps", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("tasks");
      let last = 0;
      const call = (name, input, content, is_error = false) => {
        const id = `t${++last}`;
        claudeLine(c, { type: "assistant", message: { content: [{ type: "tool_use", id, name, input }] } });
        claudeLine(c, {
          type: "user",
          message: { content: [{ type: "tool_result", tool_use_id: id, content, is_error }] },
        });
      };
      const create = (n, subject) => call("TaskCreate", { subject }, `Task #${n} created successfully: ${subject}`);
      const update = (taskId, status) => call("TaskUpdate", { taskId, status }, `Updated task #${taskId} status`);
      const list = () => [c.progress, ...$$(".cv-plan-item", c.plan).map((x) => `${x.classList[1]} ${x.textContent}`)];
      c.proto = { ...c.proto, send: async () => {} };
      chatUser(c, "go");
      chatBusy(c, true);
      create(1, "Read");
      create(2, "Write");
      create(3, "Test");
      update("1", "completed");
      update("2", "in_progress");
      const out = { first: list(), steps: $$(".cv-step", c.col).length, icon: !!$(".cv-plan summary svg", c.col) };
      call("TaskUpdate", { taskId: "2", status: "completed" }, "No such task", true);
      update("3", "deleted");
      out.refused = list();
      chatBusy(c, false);
      // The next message: what was done before it is not its progress.
      chatUser(c, "go on");
      chatBusy(c, true);
      out.fresh = c.progress;
      update("2", "completed");
      out.next = list();
      out.blocks = $$(".cv-plan", c.col).length;
      chatBusy(c, false);
      return out;
    });
    assert.deepEqual(seen, {
      first: ["1/3", "completed Read", "in_progress Write", "pending Test"],
      steps: 0,
      icon: true,
      refused: ["1/2", "completed Read", "in_progress Write"],
      fresh: "",
      next: ["1/1", "completed Write"],
      blocks: 2,
    });
  });

  test("come back with a conversation opened again", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("past");
      chatDrawPast(c, [
        { user: true, blocks: [{ text: "go" }] },
        {
          blocks: [
            { tool: "TaskCreate", id: "a", input: { subject: "Read" }, summary: "" },
            { result: "a", ok: true, output: "Task #1 created successfully: Read" },
            { tool: "TaskUpdate", id: "b", input: { taskId: "1", status: "completed" }, summary: "" },
            { result: "b", ok: true, output: "Updated task #1 status" },
          ],
        },
      ]);
      return [$$(".cv-plan-item.completed", c.col).map((x) => x.textContent), $$(".cv-step", c.col).length];
    });
    assert.deepEqual(seen, [["Read"], 0]);
  });
});

describe("writing a long message", () => {
  test("the end of the thread stays in view as the box grows and shrinks, not when reading higher up", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      // Time for the scroll events, then for what follows the sizes.
      const settle = () => new Promise((done) => setTimeout(done, 80));
      const gap = (c) => Math.round(c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight);
      const c = openChat("long");
      for (let i = 0; i < 60; i++) chatAdd(c, c.col, el("p", "", `line ${i}`));
      await settle();
      const type = async (lines, chat = c) => {
        chat.input.value = Array(lines).fill("text").join("\n");
        chat.input.dispatchEvent(new Event("input", { bubbles: true }));
        await settle();
        return gap(chat);
      };
      const gaps = [];
      for (const lines of [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 4, 1]) gaps.push(await type(lines));
      const tall = c.input.offsetHeight;
      c.log.scrollTop = 200;
      await settle();
      await type(8);
      const out = { gaps, grew: c.input.offsetHeight > tall, top: c.log.scrollTop };
      // Held under the user's message: a short answer keeps its end in view, a long one its start.
      const held = async (name, over) => {
        const d = openChat(name);
        for (let i = 0; i < 40; i++) chatAdd(d, d.col, el("p", "", `line ${i}`));
        d.hold = chatAdd(d, d.col, el("div", "cv-me", "question"));
        while (d.log.scrollHeight - d.log.clientHeight < chatHoldTop(d) + over)
          chatAdd(d, d.col, el("p", "", "answer"));
        await settle();
        const start = d.log.scrollTop;
        await type(8, d);
        return [gap(d), d.log.scrollTop - start];
      };
      out.short = (await held("short", -20))[0];
      out.start = (await held("start", 400))[1];
      return out;
    });
    assert.deepEqual(seen, { gaps: Array(12).fill(0), grew: true, top: 200, short: 0, start: 0 });
  });
});

describe("getting ready", () => {
  test("the quota is the one of the model a new conversation will start with", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const limit = (group, percent) => ({ group, window: "session", percent, resets_at: "" });
      const limits = [limit("Gemini Models", 14), limit("Claude and GPT models", 100)];
      const list = [
        { value: "m1", name: "Gemini Neon" },
        { value: "m2", name: "Claude Opus" },
      ];
      const configOptions = [{ id: "model", category: "model", currentValue: "m1", options: list }];
      const answers = { initialize: {}, "session/new": { sessionId: "s1", configOptions } };
      const c = openChat("first");
      Object.assign(c, { agent: "agy", proto: acpProto });
      const starting = acpStart(c, {});
      for (let i = 0; i < 50 && !c.acp.sessionId; i++) {
        for (const [id, done] of [...c.acp.pending]) {
          const sent = window.calls.flatMap(([, a]) => JSON.stringify(a || {}));
          const method = sent.some((x) => x.includes("session/new")) ? "session/new" : "initialize";
          c.acp.pending.delete(id);
          done({ result: answers[method] });
        }
        await new Promise((r) => setTimeout(r, 20));
      }
      await starting;
      const names = (model, session = null) => {
        const n = openChat("next");
        Object.assign(n, { agent: "agy", runModel: model });
        n.opts.model = { current: model, list: [] };
        state.current = { key: "next", session, draft: { cwd: "/h/x", cli: "agy", model } };
        return quotaFamily(limits).map((l) => l.group);
      };
      return {
        unasked: names(""),
        asked: names("m2"),
        resumed: names("", { id: "next", agent: "agy" }).length,
      };
    });
    assert.deepEqual(seen, { unasked: ["Gemini Models"], asked: ["Claude and GPT models"], resumed: 2 });
  });

  test("pointed at, the usage card adds the other assistants without moving the list", async () => {
    const seen = await odesk.run(async () => {
      const wait = (ms) => new Promise((r) => setTimeout(r, ms));
      const limit = (group, window, percent) => ({ group, window, percent, resets_at: "2027-01-05T10:00:00Z" });
      state.installedAgents = ["claude", "copilot", "agy", "opencode"];
      window.answers.agent_quota = async ({ agent }) => {
        if (agent === "copilot") throw new Error("no answer");
        if (agent === "agy") return [limit("Gemini Models", "week", 10), limit("Claude and GPT models", "week", 80)];
        return [limit("", "session", 40), limit("", "week", 20)];
      };
      quota.cache.clear();
      await refreshQuota(true);
      const box = $("#quotaBox");
      const list = () => Math.round($("#convs").getBoundingClientRect().height);
      const names = () => $$(".q-head-name", box).map((n) => n.textContent);
      const asked = () => window.calls.filter(([cmd]) => cmd === "agent_quota").map(([, a]) => a.agent);
      const point = (type) => box.dispatchEvent(new MouseEvent(type));
      const out = { folded: names(), height: list() };
      window.calls.length = 0;
      point("mouseenter");
      point("mouseleave");
      await wait(350);
      out.passing = asked();
      point("mouseenter");
      await wait(350);
      Object.assign(out, { open: names(), openHeight: list(), asked: asked() });
      out.percents = $$(".q-p", box).map((p) => p.textContent);
      out.note = $(".q-note", box)?.textContent === T("quota.failed_short");
      out.dates = $$(".q-when", box).length;
      point("mouseleave");
      out.left = names();
      point("mouseenter");
      await wait(350);
      out.askedAgain = asked().length;
      box.click();
      await wait(50);
      out.clicked = [names().length, $("#quotaPop").hidden];
      return out;
    });
    assert.deepEqual(seen.folded, ["Claude Code"]);
    assert.deepEqual(seen.passing, []);
    assert.deepEqual(seen.open, ["Copilot", "Antigravity", "Claude Code"]);
    assert.deepEqual(seen.asked, ["copilot", "agy"]);
    assert.deepEqual(seen.percents, ["10%", "80%", "40%", "20%"]);
    assert.deepEqual([seen.note, seen.dates], [true, 4]);
    assert.equal(seen.openHeight, seen.height);
    assert.deepEqual(seen.left, ["Claude Code"]);
    assert.equal(seen.askedAgain, 2);
    assert.deepEqual(seen.clicked, [1, false]);
  });

  test("the card of a resumed conversation stays in view as it grows", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const c = openChat("boot");
      const gap = () => Math.round(c.log.scrollHeight - c.log.scrollTop - c.log.clientHeight);
      for (let i = 0; i < 60; i++) chatAdd(c, c.col, el("p", "", `line ${i}`));
      chatBoot(c);
      chatAdd(c, c.col, c.startLine);
      await frame();
      const gaps = [];
      for (const step of ["scan", "space", "agent"]) {
        chatBootStep(c, step);
        chatBootDetail(c, "Checking the folders the agent will see for secrets\n".repeat(8));
        await frame();
        gaps.push(gap());
      }
      // A reader gone up is left where they are.
      c.log.scrollTop = 0;
      await frame();
      chatBootDetail(c, "Another line");
      await frame();
      const top = c.log.scrollTop;
      chatStartGone(c);
      return [gaps, top];
    });
    assert.deepEqual(seen, [[0, 0, 0], 0]);
  });

  test("when startup fails, Details of the start scrolls to the error at the bottom and stops starting", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const frame = () => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)));
      const c = openChat("fail-start");
      c.t.starting = true;
      let rejected = false;
      c.acp = { next: 1, pending: new Map([[1, (msg) => (rejected = !!msg.error)]]), sessionId: null, queue: [] };
      for (let i = 0; i < 40; i++) chatLog(c, `[i] setup line ${i}`);
      chatLog(c, "[-] Failed to run agy: [Errno 122] Disk quota exceeded");
      chatEnded(c, 1);
      await frame();
      const pre = c.logBox.querySelector("pre");
      return {
        open: c.logBox.open,
        scrolled: pre.scrollTop > 0 && pre.scrollHeight - pre.scrollTop - pre.clientHeight <= 2,
        starting: c.t.starting,
        rejected,
      };
    });
    assert.deepEqual(seen, { open: true, scrolled: true, starting: false, rejected: true });
  });

  test("an assistant that stops in the middle of an answer says so once, without an error", async () => {
    await withChat();
    const seen = await odesk.run(async () => {
      const c = openChat("stop-mid-turn");
      c.started = true;
      c.acp = { next: 1, pending: new Map(), sessionId: "s", queue: [] };
      acpSend(c, "hello", []);
      const asked = c.acp.pending.size;
      chatEnded(c, 1);
      await new Promise((done) => setTimeout(done, 50));
      return {
        asked,
        errors: c.col.querySelectorAll(".cv-err").length,
        ends: c.col.querySelectorAll(".cv-end").length,
        busy: !!c.busy,
      };
    });
    assert.deepEqual(seen, { asked: 1, errors: 0, ends: 1, busy: false });
  });

  test("the ring of a tab getting ready has its own space's colour, not the one on screen", async () => {
    const color = await odesk.run(() => {
      document.documentElement.style.setProperty("--accent", "rgb(255, 0, 255)");
      const group = el("div", "tab-group");
      group.style.setProperty("--grp", "rgb(200, 150, 0)");
      const ring = el("span", "tab-spin");
      group.append(ring);
      document.body.append(group);
      const seen = getComputedStyle(ring).borderTopColor;
      group.remove();
      document.documentElement.style.removeProperty("--accent");
      return seen;
    });
    assert.equal(color, "rgb(200, 150, 0)");
  });

  test("usage: a model's name looks like a title, and reset times stay on one line", async () => {
    await withChat();
    const seen = await odesk.run(() => {
      const c = openChat("usage");
      const limit = (window, group) => ({ window, group, percent: 10, resets_at: "2030-01-01T00:00:00Z" });
      const body = chatUsageBody(c, [limit("session"), limit("week"), limit("week", "Fable")]);
      chatInfoShow(c, "Usage", body);
      const title = getComputedStyle(body.querySelector(".cv-usage-gname"));
      const label = getComputedStyle(body.querySelector(".q-l"));
      const out = {
        text: title.color === getComputedStyle(c.root).color && title.color !== label.color,
        bigger: parseFloat(title.fontSize) > parseFloat(label.fontSize),
        line: title.borderTopWidth,
        wrap: getComputedStyle(body.querySelector(".cv-usage-reset")).whiteSpace,
      };
      chatInfoHide(c);
      return out;
    });
    assert.deepEqual(seen, { text: true, bigger: true, line: "1px", wrap: "nowrap" });
  });
});
