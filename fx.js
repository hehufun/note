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

  // 音效：键入=高频脆响，删除=低频闷响，随连击加重
  function keySound(combo, del) {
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

      var src = AC.createBufferSource();
      src.buffer = noise;
      var bp = AC.createBiquadFilter();
      bp.type = del ? "lowpass" : "bandpass";
      bp.frequency.value = del ? 320 + combo * 40 + Math.random() * 90 : 1900 + Math.random() * 800 + combo * 50;
      bp.Q.value = del ? 0.7 : 1.1;
      var g = AC.createGain();
      g.gain.setValueAtTime(0.0001, t);
      g.gain.exponentialRampToValueAtTime(Math.min((del ? 0.46 : 0.3) + combo * 0.016 + Math.random() * 0.06, 0.6), t + 0.003);
      g.gain.exponentialRampToValueAtTime(0.0001, del ? t + 0.09 : t + 0.05);
      src.connect(bp);
      bp.connect(g);
      g.connect(AC.destination);
      src.start(t);
      src.stop(del ? t + 0.11 : t + 0.07);

      var o = AC.createOscillator();
      o.type = del ? "triangle" : "sine";
      var f = del ? 90 + Math.random() * 25 - combo * 4 : 150 + Math.random() * 35 + combo * 7;
      o.frequency.setValueAtTime(f, t);
      o.frequency.exponentialRampToValueAtTime(f * (del ? 0.45 : 0.6), del ? t + 0.085 : t + 0.045);
      var og = AC.createGain();
      og.gain.setValueAtTime(Math.min(0.19 + combo * 0.014, 0.32), t);
      og.gain.exponentialRampToValueAtTime(0.0001, del ? t + 0.09 : t + 0.055);
      o.connect(og);
      og.connect(AC.destination);
      o.start(t);
      o.stop(del ? t + 0.1 : t + 0.06);
    } catch (err) {}
  }

  function fxDone() {
    if (this.parentNode) this.parentNode.removeChild(this);
  }

  // 删空全文：全屏爆炸（动画全在 CSS，JS 只切 class + 撒碎片）
  var blastTimer = 0;
  function bigBlast() {
    if (wrap.classList.contains("noring")) return;
    blast.classList.remove("on");
    void blast.offsetWidth;
    blast.classList.add("on");
    clearTimeout(blastTimer);
    blastTimer = setTimeout(function () { blast.classList.remove("on"); }, 1150);
    for (var k = 0; k < 48; k++) {
      var q = document.createElement("i");
      var a = Math.random() * Math.PI * 2, dist = 34 + Math.random() * 92;
      var emo = k % 8 === 0;
      var cs = "left:50%;top:50%;--x:" + (Math.cos(a) * dist).toFixed(1) + "vmin;--y:" + (Math.sin(a) * dist).toFixed(1) + "vmin;--c:" + FX_COLORS[(Math.random() * FX_COLORS.length) | 0] + ";--s:" + (6 + Math.random() * 12 | 0) + "px;--r:" + (Math.random() < 0.5 ? "50%" : "1px") + ";--t:" + ((Math.random() * 360) | 0) + "deg";
      if (emo) {
        q.textContent = ["💥", "💢", "🔥", "⚡", "❌"][(Math.random() * 5) | 0];
        cs += ";--fs:" + (22 + Math.random() * 20 | 0) + "px;background:none;width:auto;height:auto;border-radius:0";
      }
      q.style.cssText = cs;
      q.addEventListener("animationend", fxDone);
      blast.appendChild(q);
    }
  }

  // 连击分级：只改 LV1 一个数字，LV2 与上限按 +20 递推
  var LV1 = 16, LV2 = LV1 + 20, COMBO_CAP = LV2 + 20;

  // 打字特效：按连击分三级，class 交给 CSS 决定叠哪些效果
  //   Lv0 combo<LV1   只有粒子
  //   Lv1 combo>=LV1  + 输入区域挤压 + 闪动（回车=炫彩）
  //   Lv2 combo>=LV2  + 页面颤抖
  function typeFx(e) {
    if (wrap.classList.contains("noring")) return;
    var it = (e && e.inputType) || "";
    var del = /^delete/.test(it);
    var paste = /Paste/.test(it);
    var enter = /LineBreak|Paragraph/.test(it);
    if (del && ed.value.length === 0) bigBlast();

    var now = performance.now();
    fxCombo = now - lastFx < 420 ? Math.min(fxCombo + 1, COMBO_CAP) : 0;
    lastFx = now;

    var base = enter ? 9 : del ? 6 : 3;
    var burst = fxCombo >= LV2 ? (fxCombo - LV2 + 1) * 2.5 : 0;
    var tier = fxCombo >= LV2 ? " combo fast" : fxCombo >= LV1 ? " combo" : "";
    var cls = "hit" + tier + (del ? " del" : paste ? " paste" : enter ? " enter" : "");
    // 先清空并强制回流，保证连续相同 class 时动画也能重播
    document.body.className = "";
    void document.body.offsetWidth;
    document.body.style.setProperty("--sa", (base + fxCombo * 1.3 + burst).toFixed(1) + "px");
    document.body.className = cls;

    var rc = caretRect();
    if (rc) {
      var wr = wrap.getBoundingClientRect();
      var x = Math.max(2, Math.min(wr.width - 3, rc.left - wr.left - 1));
      var y = Math.max(2, Math.min(wr.height - 3, rc.top - wr.top - 1 + (rc.height || 30) / 2));
      var n = (del ? 6 : 4) + fxCombo * 2 + (paste ? 8 : 0);
      while (fx.children.length > 120) fx.removeChild(fx.firstChild);
      for (var i = 0; i < n; i++) {
        var p = document.createElement("i");
        var ang = Math.random() * Math.PI * 2, d = (del ? 24 : 18) + Math.random() * 38 + fxCombo * 4;
        var tx = Math.cos(ang) * d, ty = Math.sin(ang) * d - (del ? 0 : 16);
        var emo = fxCombo >= 2 && Math.random() < (del ? 0.1 : 0.06) + fxCombo * 0.025;
        var css = "left:" + x.toFixed(1) + "px;top:" + y.toFixed(1) + "px;--x:" + tx.toFixed(1) + "px;--y:" + ty.toFixed(1) + "px;--t:" + ((Math.random() * 180 - 90) | 0) + "deg;animation-duration:" + (480 + Math.random() * 340 | 0) + "ms";
        if (emo) {
          p.textContent = (del ? DEL_EMO : FX_EMO)[(Math.random() * FX_EMO.length) | 0];
          css += ";--s:0px;--fs:" + (16 + fxCombo * 2).toFixed(1) + "px;background:none;border-radius:0;width:auto;height:auto";
        } else if (del) {
          var ds = (6 + Math.random() * 8 + fxCombo * 0.8).toFixed(1);
          css += ";--c:" + DEL_COLORS[(Math.random() * DEL_COLORS.length) | 0] + ";--s:" + ds + "px;--asp:" + (1.8 + Math.random() * 2).toFixed(1) + ";--spin:" + ((Math.random() < 0.5 ? -1 : 1) * (120 + Math.random() * 240) | 0) + "deg;animation-name:fxshard";
          p.className = "del";
        } else {
          var size = (4 + Math.random() * 6 + fxCombo * 0.6).toFixed(1);
          css += ";--c:" + FX_COLORS[(Math.random() * FX_COLORS.length) | 0] + ";--s:" + size + "px;--r:" + (Math.random() < 0.5 ? "50%" : "1px");
        }
        p.style.cssText = css;
        p.addEventListener("animationend", fxDone);
        fx.appendChild(p);
      }
    }
    keySound(fxCombo, del);
  }

  window.noteFx = { size: sizeRing, pulse: ringPulse, type: typeFx };
  sizeRing();
})();
