(function () {
  "use strict";

  var wrap = document.getElementById("wrap"),
      ed = document.getElementById("note-editor"),
      hl = document.getElementById("hl");
  if (!wrap || !ed || !hl) return;

  // 特效节点由本模块自建，核心 HTML 里不含这些
  var halo = document.createElement("div");
  halo.className = "halo";
  wrap.appendChild(halo);

  var fx = document.createElement("div");
  fx.className = "fx";
  wrap.appendChild(fx);

  var flash = document.createElement("div");
  flash.className = "flash";
  wrap.appendChild(flash);

  var ring = document.createElement("div");
  ring.className = "ring";
  ring.innerHTML = "<i></i><b></b>";
  wrap.appendChild(ring);

  var blast = document.createElement("div");
  blast.className = "blast";
  blast.innerHTML = '<div class="sheet"></div><div class="rays"></div><div class="wave w1"></div><div class="wave w2"></div><div class="wave w3"></div><div class="core">💥</div><div class="core c2">💢</div>';
  document.body.appendChild(blast);

  // 连击到顶奖杯：累积星数，轻量浮层动画，不触发全屏爆炸
  var trophy = document.createElement("div");
  trophy.className = "trophy";
  trophy.innerHTML = '<div class="cup">🏆</div><div class="stars"></div>';
  document.body.appendChild(trophy);

  // 作画系效果层（sakuga 风格）：独立于卡片，CSS 动画 + animationend 自清，不随每键触发
  var skLayer = document.createElement("div");
  skLayer.className = "sk-layer";
  document.body.appendChild(skLayer);

  // 跑马灯尺寸：用卡片对角线作为旋转层直径
  var ringW = 0, ringH = 0;
  function sizeRing() {
    var w = wrap.offsetWidth, h = wrap.offsetHeight;
    if (!w || !h || (w === ringW && h === ringH)) return;
    ringW = w;
    ringH = h;
    wrap.style.setProperty("--d", Math.ceil(Math.sqrt(w * w + h * h)) + 8 + "px");
  }

  // 跑马灯转速：收集两条动画，统一改 playbackRate
  var ringAs = [], ringEls = ring.querySelectorAll("i,b");
  for (var ri = 0; ri < ringEls.length; ri++) {
    var al = ringEls[ri].getAnimations ? ringEls[ri].getAnimations() : [];
    for (var aj = 0; aj < al.length; aj++) ringAs.push(al[aj]);
  }
  function setRingRate(r) {
    for (var i = 0; i < ringAs.length; i++) ringAs[i].playbackRate = r;
  }

  var ringE = 0, ringLast = 0, ringRaf = 0, ringRate = 1;
  function ringFrame(t) {
    var dt = ringLast ? Math.min(t - ringLast, 100) : 16;
    ringLast = t;
    ringE *= Math.exp(-dt / 700);
    var target = Math.min(1 + Math.pow(Math.max(0, ringE - 4.5), 1.45) * 2.2, 14);
    ringRate += (target - ringRate) * (1 - Math.exp(-dt / 300));
    setRingRate(ringRate);
    if (ringE > 4.55 || Math.abs(ringRate - 1) > 0.005) {
      ringRaf = requestAnimationFrame(ringFrame);
    } else {
      ringE = 0;
      ringRaf = 0;
      ringLast = 0;
      ringRate = 1;
      setRingRate(1);
    }
  }
  function ringPulse() {
    ringE = Math.min(ringE + 1, 30);
    if (!ringRaf) {
      ringLast = 0;
      ringRaf = requestAnimationFrame(ringFrame);
    }
  }

  // 粒子配色：插入=彩色火花，删除=红橙碎片
  var FX_COLORS = ["#ff1744", "#ff9100", "#ffea00", "#76ff03", "#00e5ff", "#2979ff", "#d500f9", "#ff007f", "#fff"];
  var FX_EMO = ["💥", "⚡", "✨", "🔥", "🌟"];
  var DEL_COLORS = ["#ff453a", "#ff9f0a", "#ffd60a", "#ff2d55", "#fff"];
  var DEL_EMO = ["💢", "💥", "🩸", "⚡", "❌"];
  var lastFx = 0, fxCombo = 0, AC = null, noise = null;

  // 光标在镜像层的位置（粒子从这里喷出）
  function caretRect() {
    var pos = ed.selectionEnd || ed.selectionStart || 0;
    var lines = hl.children, acc = 0;
    for (var i = 0; i < lines.length; i++) {
      var el = lines[i], len = el.textContent.length;
      if (pos <= acc + len) {
        var col = pos - acc, w = document.createTreeWalker(el, NodeFilter.SHOW_TEXT), n, left = col;
        while ((n = w.nextNode())) {
          var l = n.nodeValue.length;
          if (left <= l) {
            var rg = document.createRange();
            rg.setStart(n, left);
            rg.collapse(true);
            var rc = rg.getBoundingClientRect();
            if (rc && rc.height) return rc;
            break;
          }
          left -= l;
        }
        var lr = el.getBoundingClientRect();
        return { left: lr.left, top: lr.top, height: lr.height || 30 };
      }
      acc += len + 1;
    }
    return null;
  }

  // 音色表：按输入类型取不同滤波/波形/包络，节点数与原来一致
  //   ft/f/fr/q 滤波类型·基频·随机量·共振；g/dec 噪声增益·衰减
  //   wf/of/or/og/odec/end 振荡器波形·基频·随机量·增益·衰减·频率走向
  var TONES = {
    char:  { ft: "bandpass", f: 1900, fr: 800, q: 1.1, g: 0.30, dec: 0.05, wf: "sine",     of: 150, or: 35, og: 0.19, odec: 0.055, end: 0.6 },
    space: { ft: "lowpass",  f: 700,  fr: 200, q: 0.7, g: 0.34, dec: 0.07, wf: "sine",     of: 90,  or: 20, og: 0.22, odec: 0.08,  end: 0.5 },
    enter: { ft: "bandpass", f: 2400, fr: 600, q: 1.4, g: 0.24, dec: 0.04, wf: "sine",     of: 320, or: 40, og: 0.16, odec: 0.09,  end: 1.5 },
    del:   { ft: "lowpass",  f: 320,  fr: 90,  q: 0.7, g: 0.46, dec: 0.09, wf: "triangle", of: 90,  or: 25, og: 0.19, odec: 0.09,  end: 0.45 },
    paste: { ft: "bandpass", f: 1400, fr: 400, q: 0.9, g: 0.26, dec: 0.08, wf: "sine",     of: 200, or: 50, og: 0.14, odec: 0.07,  end: 0.8, multi: true }
  };
  var SCALE = [523.25, 587.33, 659.25, 783.99, 880]; // 连击泛音：五声音阶

  function keySound(combo, kind, hold) {
    var C = window.AudioContext || window.webkitAudioContext;
    if (!C) return;
    try {
      if (!AC) {
        AC = new C();
        var L = AC.sampleRate * 0.09 | 0;
        noise = AC.createBuffer(1, L, AC.sampleRate);
        var d = noise.getChannelData(0);
        for (var i = 0; i < L; i++) d[i] = (Math.random() * 2 - 1) * (1 - i / L) * (1 - i / L);
      }
      if (AC.state === "suspended") AC.resume();
      var t = AC.currentTime;

      // IME 候选刷新：极轻单击，只用一个噪声源
      if (hold) {
        var hs = AC.createBufferSource();
        hs.buffer = noise;
        var hgn = AC.createGain();
        hgn.gain.setValueAtTime(0.05, t);
        hgn.gain.exponentialRampToValueAtTime(0.0001, t + 0.03);
        hs.connect(hgn); hgn.connect(AC.destination);
        hs.start(t); hs.stop(t + 0.04);
        return;
      }

      var K = TONES[kind] || TONES.char;
      var cb = Math.min(combo, 40);
      var src = AC.createBufferSource();
      src.buffer = noise;
      var bp = AC.createBiquadFilter();
      bp.type = K.ft;
      bp.frequency.value = K.f + Math.random() * K.fr + cb * (K.ft === "lowpass" && kind === "del" ? 40 : kind === "space" ? 8 : 30);
      bp.Q.value = K.q;
      var g = AC.createGain();
      var peak = Math.min(K.g + combo * 0.014 + Math.random() * 0.05, 0.6);
      g.gain.setValueAtTime(0.0001, t);
      g.gain.exponentialRampToValueAtTime(peak, t + 0.003);
      if (K.multi) {
        // 粘贴：多峰包络做"唰唰唰"
        g.gain.exponentialRampToValueAtTime(peak * 0.25, t + 0.018);
        g.gain.exponentialRampToValueAtTime(peak * 0.85, t + 0.03);
        g.gain.exponentialRampToValueAtTime(peak * 0.2, t + 0.05);
      }
      g.gain.exponentialRampToValueAtTime(0.0001, t + K.dec + 0.02);
      src.connect(bp); bp.connect(g); g.connect(AC.destination);
      src.start(t); src.stop(t + K.dec + 0.04);

      var o = AC.createOscillator();
      o.type = K.wf;
      var f = K.of + Math.random() * K.or + cb * (kind === "del" ? -4 : kind === "enter" ? 3 : 5);
      o.frequency.setValueAtTime(f, t);
      o.frequency.exponentialRampToValueAtTime(Math.max(20, f * K.end), t + K.odec);
      var og = AC.createGain();
      og.gain.setValueAtTime(Math.min(K.og + combo * 0.012, 0.32), t);
      og.gain.exponentialRampToValueAtTime(0.0001, t + K.odec);
      o.connect(og); og.connect(AC.destination);
      o.start(t); o.stop(t + K.odec + 0.01);

      // 连击泛音：Lv1 以上叠加五声音阶，越打越燃
      if (combo >= LV1) {
        var h = AC.createOscillator();
        h.type = "sine";
        h.frequency.value = SCALE[combo % SCALE.length] * (kind === "del" ? 0.5 : 1);
        var hgc = AC.createGain();
        hgc.gain.setValueAtTime(Math.min(0.03 + (combo - LV1) * 0.003, 0.085), t);
        hgc.gain.exponentialRampToValueAtTime(0.0001, t + 0.12);
        h.connect(hgc); hgc.connect(AC.destination);
        h.start(t); h.stop(t + 0.13);
      }
    } catch (err) {}
  }

  function fxDone() {
    if (this.parentNode) this.parentNode.removeChild(this);
  }

  // ── 作画系原语：两色 + 描边，靠缩小/变细离场，不做淡出 ──
  var skOff = window.matchMedia && matchMedia("(prefers-reduced-motion: reduce)").matches;
  function skSpawn(el, life) {
    if (skOff || wrap.classList.contains("noring")) return;
    skLayer.appendChild(el);
    el.addEventListener("animationend", function (e) {
      if (e.target === el) fxDone.call(el);
    });
    setTimeout(function () { fxDone.call(el); }, life + 120);
  }
  function skStarPoly(n, inner) {
    var pts = [];
    for (var i = 0; i < n * 2; i++) {
      var a = (i / (n * 2)) * Math.PI * 2 - Math.PI / 2;
      var r = (i % 2 ? inner : 1) * (0.86 + Math.random() * 0.28);
      pts.push((50 + Math.cos(a) * r * 47).toFixed(1) + "% " + (50 + Math.sin(a) * r * 47).toFixed(1) + "%");
    }
    return "polygon(" + pts.join(",") + ")";
  }
  function skBurst(x, y, size, kind) {
    var d = document.createElement("div");
    d.className = "sk-burst" + (kind === "del" ? " kind-del" : "");
    d.style.cssText = "left:" + x.toFixed(1) + "px;top:" + y.toFixed(1) + "px;--sk-p:" + skStarPoly(11 + (Math.random() * 4 | 0), .42) + ";--sk-s:" + size.toFixed(0) + "px";
    d.innerHTML = "<i class=\"o\"></i><i class=\"s\"></i><i class=\"f\"></i>";
    skSpawn(d, 420);
  }
  function skLines(x, y, n, kind) {
    var d = document.createElement("div");
    d.className = "sk-lines" + (kind === "del" ? " kind-del" : "");
    var html = "";
    for (var i = 0; i < n; i++) {
      var a = (i / n) * Math.PI * 2 + (Math.random() - .5) * .3;
      html += "<i style=\"--a:" + a.toFixed(3) + "rad;--r:" + (24 + Math.random() * 32).toFixed(0) + "px;--l:" + (28 + Math.random() * 48).toFixed(0) + "px;--w:" + (2 + Math.random() * 2.5).toFixed(1) + "px;--d:" + (Math.random() * .06).toFixed(3) + "s\"></i>";
    }
    d.style.cssText = "left:" + x.toFixed(1) + "px;top:" + y.toFixed(1) + "px";
    d.innerHTML = html;
    skSpawn(d, 380);
  }
  function skSlash(x, y, ang, size, kind) {
    var d = document.createElement("div");
    d.className = "sk-slash" + (kind === "del" ? " kind-del" : "");
    d.style.cssText = "left:" + x.toFixed(1) + "px;top:" + y.toFixed(1) + "px;--a:" + ang.toFixed(2) + "rad;--sk-s:" + size.toFixed(0) + "px";
    skSpawn(d, 380);
  }
  function skKira(x, y, size) {
    var d = document.createElement("div");
    d.className = "sk-kira";
    d.style.cssText = "left:" + x.toFixed(1) + "px;top:" + y.toFixed(1) + "px;--sk-s:" + size.toFixed(0) + "px";
    skSpawn(d, 440);
  }

  // 大特效独占窗口：清空已有粒子 + 1.6s 内不发射新粒子，给动画腾出空间
  var fxMute = 0;
  function clearSpace(now) {
    fxMute = now + 1600;
    while (fx.firstChild) fx.removeChild(fx.firstChild);
    while (skLayer.firstChild) skLayer.removeChild(skLayer.firstChild);
  }

  // 全屏大爆炸：删空正文 / 一次打出很多 / 一次删掉很多
  // 动画全在 CSS，JS 只切 class + 撒 48 个碎片；带冷却，避免连续触发
  var blastTimer = 0, lastBlast = 0, BLAST_COOL = 700;
  function bigBlast(kind) {
    if (wrap.classList.contains("noring")) return;
    var now = performance.now();
    if (now - lastBlast < BLAST_COOL) return;
    lastBlast = now;
    clearSpace(now);
    kind = kind || "add";
    var cols = kind === "del" ? DEL_COLORS : FX_COLORS;
    var emos = kind === "del" ? ["💢", "💥", "🩸", "⚡", "❌"] : ["💥", "✨", "🔥", "⚡", "🌟"];
    var cores = blast.querySelectorAll(".core");
    if (cores[0]) cores[0].textContent = kind === "combo" ? "🏆" : kind === "del" ? "💥" : "🎉";
    if (cores[1]) cores[1].textContent = kind === "combo" ? "🥇" : "💢";
    blast.className = "blast";
    void blast.offsetWidth;
    blast.className = "blast on kind-" + kind;
    clearTimeout(blastTimer);
    blastTimer = setTimeout(function () { blast.className = "blast"; }, 1150);
    var cx = innerWidth / 2, cy = innerHeight / 2;
    skBurst(cx, cy, kind === "del" ? 220 : 190, kind);
    skLines(cx, cy, 12, kind);
    if (kind === "del") skSlash(cx, cy, -0.62, Math.min(innerWidth, innerHeight) * .5, "del");
    else { skKira(cx - 90, cy - 70, 58); skKira(cx + 100, cy + 60, 44); }
    for (var k = 0; k < 48; k++) {
      var q = document.createElement("i");
      var a = Math.random() * Math.PI * 2, dist = 34 + Math.random() * 92;
      var emo = k % 8 === 0;
      var cs = "left:50%;top:50%;--x:" + (Math.cos(a) * dist).toFixed(1) + "vmin;--y:" + (Math.sin(a) * dist).toFixed(1) + "vmin;--c:" + cols[(Math.random() * cols.length) | 0] + ";--s:" + (6 + Math.random() * 12 | 0) + "px;--r:" + (Math.random() < 0.5 ? "50%" : "1px") + ";--t:" + ((Math.random() * 360) | 0) + "deg";
      if (emo) {
        q.textContent = emos[(Math.random() * emos.length) | 0];
        cs += ";--fs:" + (22 + Math.random() * 20 | 0) + "px;background:none;width:auto;height:auto;border-radius:0";
      }
      q.style.cssText = cs;
      q.addEventListener("animationend", fxDone);
      blast.appendChild(q);
    }
  }

  // 连击到顶：奖杯加一颗星，连击归零重新计数（动画全在 CSS）
  var trophyTimer = 0;
  function trophyShow() {
    clearSpace(performance.now());
    starCount++;
    var stars = trophy.querySelector(".stars");
    if (stars) stars.textContent = "⭐".repeat(Math.min(starCount, 12));
    trophy.classList.remove("on");
    void trophy.offsetWidth;
    trophy.classList.add("on");
    clearTimeout(trophyTimer);
    trophyTimer = setTimeout(function () { trophy.classList.remove("on"); }, 1400);
    var tx = innerWidth / 2, ty = innerHeight * .42;
    skBurst(tx, ty, 150, "add");
    skLines(tx, ty, 9, "add");
    skKira(tx - 110, ty - 40, 56);
    skKira(tx + 120, ty + 30, 48);
  }

  // 连击难度：整体抬高；COMBO_MS 越小越难维持，LV1/LV2/CAP 越高越难触发
  var COMBO_MS = 300, LV1 = 46, LV2 = 96, COMBO_CAP = 166;
  // 批量判定：单次变化字数 >= BULK_N 触发大爆炸
  var BULK_N = 5, lastLen = 0, starCount = 0, lastTier = 0;

  // 打字特效：按连击分三级，class 交给 CSS 决定叠哪些效果
  //   Lv0 combo<LV1   只有粒子
  //   Lv1 combo>=LV1  + 输入区域挤压 + 闪动（回车=炫彩）
  //   Lv2 combo>=LV2  + 页面颤抖
  function typeFx(e, hold) {
    if (wrap.classList.contains("noring")) return;
    var it = (e && e.inputType) || "";
    var del = /^delete/.test(it);
    var paste = /Paste/.test(it);
    var enter = /LineBreak|Paragraph/.test(it);
    var space = /^[ \t]+$/.test((e && e.data) || "") && !enter;

    // 单次变化字数：识别"打出很多 / 删掉很多"（IME 候选刷新 ed.value 不变，delta=0）
    var len = ed.value.length, delta = len - lastLen;
    lastLen = len;
    var bulk = false;
    if (del && len === 0) { bigBlast("del"); bulk = true; }
    else if (!hold && delta >= BULK_N) { bigBlast("add"); bulk = true; }
    else if (!hold && delta <= -BULK_N) { bigBlast("del"); bulk = true; }

    var now = performance.now();
    if (bulk) {
      fxCombo = 0;
      lastFx = now;
    }
    if (hold) {
      // IME 候选刷新只延续连击时间，不计连击数
      if (now - lastFx >= COMBO_MS) fxCombo = 0;
    } else {
      fxCombo = now - lastFx < COMBO_MS ? Math.min(fxCombo + 1, COMBO_CAP) : 0;
    }
    lastFx = now;

    var base = enter ? 9 : del ? 6 : 3;
    var burst = fxCombo >= LV2 ? Math.min((fxCombo - LV2 + 1) * 2.5, 16) : 0;
    var tier = fxCombo >= LV2 ? " combo fast" : fxCombo >= LV1 ? " combo" : "";
    var cls = "hit" + tier + (del ? " del" : paste ? " paste" : enter ? " enter" : "");
    // 先清空并强制回流，保证连续相同 class 时动画也能重播
    document.body.className = "";
    void document.body.offsetWidth;
    document.body.style.setProperty("--sa", (base + Math.min(fxCombo, 24) * 1.3 + burst).toFixed(1) + "px");
    document.body.className = cls;

    // 连击到顶：奖杯加星 + 连击归零重新计数，暂缓粒子堆叠
    if (fxCombo >= COMBO_CAP) {
      trophyShow();
      fxCombo = 0;
      lastFx = now;
      tier = "";
      cls = "hit";
      document.body.className = cls;
    }

    var rc = caretRect();
    // 升阶瞬间触发一次作画系冲击，不进入逐字粒子路径
    var tierIdx = fxCombo >= LV2 ? 2 : fxCombo >= LV1 ? 1 : 0;
    if (tierIdx > lastTier && !bulk && !hold && rc && now >= fxMute) {
      var sx = rc.left + 4, sy = rc.top + (rc.height || 30) / 2;
      skBurst(sx, sy, tierIdx === 2 ? 132 : 92, del ? "del" : "add");
      skLines(sx, sy, tierIdx === 2 ? 9 : 6, del ? "del" : "add");
      if (tierIdx === 2) skKira(sx + 42, sy - 28, 40);
    }
    lastTier = tierIdx;
    if (rc && now >= fxMute) {
      var wr = wrap.getBoundingClientRect();
      var x = Math.max(2, Math.min(wr.width - 3, rc.left - wr.left - 1));
      var y = Math.max(2, Math.min(wr.height - 3, rc.top - wr.top - 1 + (rc.height || 30) / 2));
      var n = (del ? 6 : 4) + Math.min(fxCombo, 20) * 2 + (paste ? 8 : 0);
      while (fx.children.length > 120) fx.removeChild(fx.firstChild);
      for (var i = 0; i < n; i++) {
        var p = document.createElement("i");
        var ang = Math.random() * Math.PI * 2, d = (del ? 24 : 18) + Math.random() * 38 + Math.min(fxCombo, 20) * 4;
        var tx = Math.cos(ang) * d, ty = Math.sin(ang) * d - (del ? 0 : 16);
        var emo = fxCombo >= 2 && Math.random() < Math.min(0.06 + fxCombo * 0.025, 0.3);
        var css = "left:" + x.toFixed(1) + "px;top:" + y.toFixed(1) + "px;--x:" + tx.toFixed(1) + "px;--y:" + ty.toFixed(1) + "px;--t:" + ((Math.random() * 180 - 90) | 0) + "deg;animation-duration:" + (480 + Math.random() * 340 | 0) + "ms";
        if (emo) {
          p.textContent = (del ? DEL_EMO : FX_EMO)[(Math.random() * FX_EMO.length) | 0];
          css += ";--s:0px;--fs:" + Math.min(16 + fxCombo * 2, 34).toFixed(1) + "px;background:none;border-radius:0;width:auto;height:auto";
        } else if (del) {
          var ds = (6 + Math.random() * 8 + Math.min(fxCombo, 16) * 0.8).toFixed(1);
          css += ";--c:" + DEL_COLORS[(Math.random() * DEL_COLORS.length) | 0] + ";--s:" + ds + "px;--asp:" + (1.8 + Math.random() * 2).toFixed(1) + ";--spin:" + ((Math.random() < 0.5 ? -1 : 1) * (120 + Math.random() * 240) | 0) + "deg;animation-name:fxshard";
          p.className = "del";
        } else {
          var size = (4 + Math.random() * 6 + Math.min(fxCombo, 16) * 0.6).toFixed(1);
          css += ";--c:" + FX_COLORS[(Math.random() * FX_COLORS.length) | 0] + ";--s:" + size + "px;--r:" + (Math.random() < 0.5 ? "50%" : "1px");
        }
        p.style.cssText = css;
        p.addEventListener("animationend", fxDone);
        fx.appendChild(p);
      }
    }
    keySound(fxCombo, del ? "del" : paste ? "paste" : enter ? "enter" : space ? "space" : "char", hold);
  }

  window.noteFx = { size: sizeRing, pulse: ringPulse, type: typeFx, sync: function () { lastLen = ed.value.length; } };
  sizeRing();
  lastLen = ed.value.length;
})();
