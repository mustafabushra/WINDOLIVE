{
  const REPO = "mustafabushra/WINDOLIVE";
  const MSI = "Windolive-windows-x64.msi";
  const root = document.documentElement;
  const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
  const $ = (s, el = document) => el.querySelector(s);
  const $$ = (s, el = document) => [...el.querySelectorAll(s)];
  const wait = ms => new Promise(r => setTimeout(r, ms));

  /* ---------- language ---------- */
  let lang = "ar";
  const setLang = l => {
    lang = l;
    root.lang = l;
    root.dir = l === "ar" ? "rtl" : "ltr";
    try { localStorage.setItem("wl-lang", l); } catch (e) {}
    buildTabs();
    // Some Settings sections have only an Arabic picture.
    showPane("ai");
    if (stage && run) play(cur);
  };
  const q = new URLSearchParams(location.search).get("lang");
  let saved = null;
  try { saved = localStorage.getItem("wl-lang"); } catch (e) {}

  /* ---------- nav ---------- */
  const nav = $("#nav"), links = $("#links"), menu = $("#menu");
  const onScroll = () => nav.classList.toggle("scrolled", scrollY > 10);
  addEventListener("scroll", onScroll, { passive: true });
  onScroll();
  menu.addEventListener("click", () => {
    const open = links.classList.toggle("open");
    menu.setAttribute("aria-expanded", open);
  });
  links.addEventListener("click", e => {
    if (e.target.closest("a")) { links.classList.remove("open"); menu.setAttribute("aria-expanded", false); }
  });
  $("#lang").addEventListener("click", () => setLang(lang === "ar" ? "en" : "ar"));

  /* ---------- reveal on scroll ---------- */
  const io = new IntersectionObserver(es => es.forEach(e => {
    if (e.isIntersecting) { e.target.classList.add("in"); io.unobserve(e.target); }
  }), { threshold: .14, rootMargin: "0px 0px -40px 0px" });
  $$(".reveal").forEach((el, i) => { el.style.transitionDelay = (i % 4) * 70 + "ms"; io.observe(el); });
  // Hide-until-scrolled only once the observer is in place, so a failure never leaves the page blank.
  root.classList.add("js");
  const io2 = new IntersectionObserver(es => es.forEach(e => e.target.classList.toggle("in", e.isIntersecting)), { threshold: .3 });
  $$(".fvis").forEach(el => io2.observe(el));

  /* ---------- settings viewer ---------- */
  const showPane = (name, v = $(".setv")) => {
    $$(".stabs button", v).forEach(b => b.setAttribute("aria-selected", b.dataset.s === name));
    $$(".spane", v).forEach(p => { p.hidden = p.dataset.p !== name; });
  };
  $$(".setv").forEach(v => $$(".stabs button", v).forEach(b => b.addEventListener("click", () => showPane(b.dataset.s, v))));

  /* ---------- copy ---------- */
  $$(".copy").forEach(b => b.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(b.dataset.copy);
      const old = b.innerHTML;
      b.textContent = lang === "ar" ? "تم النسخ ✓" : "Copied ✓";
      setTimeout(() => { b.innerHTML = old; }, 1600);
    } catch (e) {}
  }));

  /* ---------- GitHub: stars + latest version ---------- */
  fetch("https://api.github.com/repos/" + REPO).then(r => r.ok ? r.json() : null).then(d => {
    if (!d || typeof d.stargazers_count !== "number") return;
    const n = d.stargazers_count.toLocaleString("en");
    // A tiny number reads worse than none, so counts show from 10 stars.
    if (d.stargazers_count < 10) return;
    $$(".stars, .stars-n").forEach(el => { el.textContent = n; });
  }).catch(() => {});
  fetch("https://api.github.com/repos/" + REPO + "/releases?per_page=100").then(r => r.ok ? r.json() : null).then(list => {
    if (!Array.isArray(list)) return;
    // Social proof: every installer download across all releases.
    let total = 0;
    list.forEach(r => (r.assets || []).forEach(a => {
      if (/\.msi$/i.test(a.name) && typeof a.download_count === "number") total += a.download_count;
    }));
    // A tiny number reads worse than none, so the counter shows from 50.
    if (total >= 50) {
      $$(".dlc, .dl-rf").forEach(el => { el.hidden = false; });
      const nums = $$(".dl-n");
      const show = v => nums.forEach(el => { el.textContent = v.toLocaleString("en"); });
      const still = window.matchMedia && matchMedia("(prefers-reduced-motion: reduce)").matches;
      if (still) show(total);
      else {
        const t0 = performance.now(), dur = 1400;
        const step = t => {
          const p = Math.min(1, (t - t0) / dur);
          show(Math.round(total * (1 - Math.pow(1 - p, 3))));
          if (p < 1) requestAnimationFrame(step);
        };
        requestAnimationFrame(step);
      }
    }
    // Latest public release (pre-releases are test builds).
    const d = list.find(r => !r.draft && !r.prerelease);
    if (!d || !d.tag_name) return;
    $$(".ver").forEach(el => { el.textContent = d.tag_name + " · MSI"; });
    $$(".vtag").forEach(el => { el.textContent = d.tag_name; });
    if (!(d.assets || []).some(a => a.name === MSI)) {
      $$("[data-dl]").forEach(a => { a.href = "https://github.com/" + REPO + "/releases"; });
    }
  }).catch(() => {});

  /* ---------- hero demo ---------- */
  const stage = $("#stage"), bar = $("#lbar"), btext = $("#ltext"), lstate = $("#lstate"), ptr = $("#ptr"), ring = $("#pring"), rip = $("#ripple"), ask = $("#ask"), tabsEl = $("#scen");
  const apps = Object.fromEntries($$(".app", stage).map(a => [a.dataset.app, a]));

  const SCENES = [
    { app: "chrome", tab: { ar: "ابحث في النت", en: "Search the web" },
      say: { ar: "افتح كروم ودوّر رحلات من جدة إلى تبوك", en: "Open Chrome and find flights from Jeddah to Tabuk" },
      steps: [
        ["bar", "work", { ar: "أفتح كروم…", en: "Opening Chrome…" }], ["open"], ["wait", 500],
        ["move", "search"], ["click"], ["bar", "work", { ar: "أكتب البحث…", en: "Typing the search…" }],
        ["type", "search", { ar: "رحلات جدة إلى تبوك", en: "flights Jeddah to Tabuk" }],
        ["bar", "work", { ar: "أضغط Enter وأتأكد من الصفحة…", en: "Pressing Enter, then checking the page…" }], ["add", "res"], ["wait", 900],
        ["bar", "done", { ar: "لقيت 3 رحلات، الأرخص أول", en: "3 flights found, cheapest first" }] ] },
    { app: "pad", tab: { ar: "اكتب ملاحظة", en: "Write a note" },
      say: { ar: "افتح المفكرة واكتب قائمة المقاضي", en: "Open Notepad and write a shopping list" },
      steps: [
        ["bar", "work", { ar: "أفتح المفكرة…", en: "Opening Notepad…" }], ["open"], ["wait", 400], ["moveXY", 30, 40],
        ["bar", "work", { ar: "أكتب…", en: "Typing…" }],
        ["type", "pad", { ar: "قائمة المقاضي:\n- حليب\n- خبز\n- قهوة\n- تمر", en: "Shopping list:\n- Milk\n- Bread\n- Coffee\n- Dates" }],
        ["bar", "done", { ar: "كتبت القائمة في المفكرة", en: "The list is in Notepad" }] ] },
    { app: "set", tab: { ar: "غيّر الإعدادات", en: "Change settings" },
      say: { ar: "شغّل الوضع الداكن", en: "Turn on dark mode" },
      steps: [
        ["bar", "work", { ar: "أفتح إعدادات الألوان…", en: "Opening Settings › Colors…" }], ["open"], ["wait", 500],
        ["move", "dark"], ["click"], ["dark"], ["wait", 700],
        ["bar", "done", { ar: "الوضع الداكن اشتغل", en: "Dark mode is on" }] ] },
    { app: "mail", tab: { ar: "أرسل إيميل", en: "Send an email" },
      say: { ar: "ارسل لأحمد إيميل إني بتأخر نص ساعة", en: "Email Ahmed that I'll be 30 minutes late" },
      steps: [
        ["bar", "work", { ar: "أفتح Outlook…", en: "Opening Outlook…" }], ["open"], ["wait", 400],
        ["type", "to", { ar: "أحمد", en: "Ahmed" }],
        ["type", "subj", { ar: "تأخير بسيط", en: "Running late" }],
        ["type", "mbody", { ar: "هلا أحمد، بتأخر نص ساعة. آسف!", en: "Hi Ahmed, I'll be 30 minutes late. Sorry!" }],
        ["move", "send"], ["bar", "work", { ar: "أستأذنك قبل الإرسال", en: "Asking you before sending" }], ["ask"], ["wait", 1300],
        ["move", "yes"], ["click"], ["unask"], ["add", "sent"], ["wait", 300],
        ["bar", "done", { ar: "أرسلت الإيميل لأحمد", en: "Email sent to Ahmed" }] ] }
  ];

  const STATE = {
    hear: { ar: "أسمعك", en: "Listening" },
    think: { ar: "يفكر", en: "Thinking" },
    work: { ar: "يشتغل", en: "Working" },
    done: { ar: "تم", en: "Done" }
  };
  const LISTEN = { ar: "مباشر: أسمعك. كلمني.", en: "Live: I'm listening. Talk to me." };

  let cur = 0, run = 0, timer = null;

  function buildTabs() {
    if (!tabsEl) return;
    tabsEl.innerHTML = "";
    SCENES.forEach((s, i) => {
      const b = document.createElement("button");
      b.type = "button";
      b.setAttribute("role", "tab");
      b.textContent = s.tab[lang];
      const pg = document.createElement("span");
      pg.className = "pg";
      b.append(pg);
      b.classList.toggle("on", i === cur);
      b.addEventListener("click", () => play(i));
      tabsEl.append(b);
    });
  }

  function setBar(tone, text) {
    btext.style.opacity = 0;
    setTimeout(() => {
      btext.textContent = text;
      lstate.textContent = STATE[tone][lang];
      bar.className = "lbar " + tone;
      ring.classList.toggle("on", tone === "work");
      btext.style.opacity = 1;
    }, 180);
  }

  function pos(el) {
    const s = stage.getBoundingClientRect(), r = el.getBoundingClientRect();
    return [((r.left + r.width * .5 - s.left) / s.width) * 100, ((r.top + r.height * .55 - s.top) / s.height) * 100];
  }
  function moveTo(x, y) { [ptr, ring].forEach(el => { el.style.left = x + "%"; el.style.top = y + "%"; }); }

  function reset() {
    Object.values(apps).forEach(a => a.classList.remove("show", "res", "sent"));
    $$(".typed", stage).forEach(t => { t.textContent = ""; t.classList.remove("typing"); });
    $$(".seg span", stage).forEach(s => s.classList.toggle("sel", s.dataset.t === "light"));
    stage.classList.remove("dark");
    ask.classList.remove("show");
    $$(".tbi[data-tb]", stage).forEach(t => t.classList.remove("on"));
  }

  async function typeInto(el, text, id) {
    el.classList.add("typing");
    for (const ch of text) {
      if (id !== run) return;
      el.textContent += ch;
      await wait(ch === "\n" ? 160 : 38 + Math.random() * 40);
    }
    el.classList.remove("typing");
  }

  async function play(i) {
    const id = ++run;
    cur = i;
    clearTimeout(timer);
    $$("button", tabsEl).forEach((b, k) => {
      b.classList.toggle("on", k === i);
      const pg = $(".pg", b);
      pg.style.transition = "none"; pg.style.width = "0";
    });
    reset();
    const sc = SCENES[i], app = apps[sc.app];
    const tb = $(`.tbi[data-tb="${sc.app}"]`, stage);
    const pgEl = $(".pg", tabsEl.children[i]);
    requestAnimationFrame(() => { pgEl.style.transition = "width 11s linear"; pgEl.style.width = "100%"; });

    moveTo(50, 78);
    setBar("hear", LISTEN[lang]);
    await wait(1100); if (id !== run) return;
    setBar("think", sc.say[lang]);
    await wait(1900); if (id !== run) return;

    for (const st of sc.steps) {
      if (id !== run) return;
      const [k, a, b] = st;
      if (k === "bar") { setBar(a, b[lang]); await wait(500); }
      else if (k === "open") { app.classList.add("show"); if (tb) tb.classList.add("on"); }
      else if (k === "wait") await wait(a);
      else if (k === "move") {
        const t = $(`[data-t="${a}"]`, stage);
        if (t) { const [x, y] = pos(t); moveTo(x, y); }
        await wait(1000);
      }
      else if (k === "moveXY") { moveTo(a, b); await wait(900); }
      else if (k === "click") {
        rip.style.left = ptr.style.left; rip.style.top = ptr.style.top;
        rip.classList.remove("go"); void rip.offsetWidth; rip.classList.add("go");
        await wait(320);
      }
      else if (k === "type") { await typeInto($(`[data-type="${a}"]`, stage), b[lang], id); await wait(250); }
      else if (k === "add") app.classList.add(a);
      else if (k === "dark") {
        stage.classList.add("dark");
        $$(".seg span", stage).forEach(s => s.classList.toggle("sel", s.dataset.t === "dark"));
      }
      else if (k === "ask") ask.classList.add("show");
      else if (k === "unask") ask.classList.remove("show");
    }
    if (id !== run) return;
    timer = setTimeout(() => play((i + 1) % SCENES.length), 2600);
  }

  setLang(q === "en" || q === "ar" ? q : saved || "ar");

  if (stage) {
    if (reduce) {
      apps.chrome.classList.add("show", "res");
      $('[data-type="search"]', stage).textContent = "رحلات جدة إلى تبوك";
      setBar("done", SCENES[0].steps.at(-1)[2][lang]);
    } else {
      // Only run the demo while it is on screen.
      let started = false;
      new IntersectionObserver(es => es.forEach(e => {
        if (e.isIntersecting && !started) { started = true; play(0); }
        else if (!e.isIntersecting && started) { started = false; run++; clearTimeout(timer); }
      }), { threshold: .25 }).observe(stage);
    }
  }
}
