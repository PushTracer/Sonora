(() => {
  const REPO = "PushTracer/Sonora";
  const RELEASE_PAGE = `https://github.com/${REPO}/releases/latest`;

  const I18N_EN = {
    skip: "Skip to content",
    nav_features: "Features",
    nav_stage: "Lyrics Stage",
    nav_themes: "Themes",
    nav_download: "Download",
    nav_faq: "FAQ",
    nav_cta: "Download",
    hero_pill: "v1.0.2 Now Available · MIT Open Source",
    hero_tagline: "Quiet glass. Pure sound.",
    hero_desc:
      "An open-source desktop Bilibili audio player powered by a native Rust streaming engine. Timecode clipping, depth-of-field lyrics, and an extensible theme plugin ecosystem.",
    hero_dl: "Free Download",
    hero_github: "View Source",
    hero_meta: "Windows 10/11 · macOS · Linux  ·  Rust + Tauri v2 + React 19",
    feat_eyebrow: "Architecture",
    feat_title: "Weightless feel. Native speed.",
    feat_sub:
      "Built on a strict Thin-UI boundary where decoding, caching, network access, and OS integration live inside pure Rust crates.",
    f1_kicker: "Rust Audio Core",
    f1_title: "Pure streaming decode with instant start.",
    f1_desc:
      "64KB Range HTTP streaming with Symphonia fMP4 decoding prioritizes FLAC and high-bitrate AAC while skipping redundant video tracks. Zero allocations and zero locks inside the realtime audio callback, paired with a 10-band parametric EQ, EBU R128 normalization, and equal-power crossfade.",
    f1_s1: "Range start chunk",
    f1_s2: "Realtime callback",
    f1_s3: "Parametric EQ",
    f2_kicker: "Timecode Clipping",
    f2_title: "Keep only the music you love.",
    f2_desc:
      "Define multiple playback segments per track or part to automatically skip intros and outros. Supports clip export, sharing, and multi-P auto-advance with active part highlighting.",
    f3_kicker: "Library",
    f3_title: "Your music, thoughtfully organized.",
    f3_desc:
      "A pinned master library with fast paged folder & season imports, virtual albums, smart playlists, local audio support, and reversible track replacement.",
    f4_kicker: "Desktop Overlays",
    f4_title: "Always within effortless reach.",
    f4_desc:
      "Liquid Glass tray popup, mini player, floating desktop lyrics, and an 8-way resizable realtime performance monitor designed to blend into your desktop.",
    f5_kicker: "Privacy & Efficiency",
    f5_title: "Light on memory. Built for trust.",
    f5_desc:
      "20Hz ticks and 60Hz FFT stream straight to DOM and Canvas. Minimizing trims idle memory. Credentials stay inside your OS keychain with signed Windows updates.",
    f5_c1: "OS Keychain Credentials",
    f5_c2: "Idle Memory Trim",
    f5_c3: "Signed In-App Updates",
    stage_eyebrow: "Now Playing",
    stage_title: "Depth, glow, and lyric flow.",
    stage_sub:
      "Live OKLCH palettes extracted from album art drive the WebGL2 mesh backdrop and spectrum. Pulls Bilibili CC subtitles first, enriches with LRCLIB and Netease, and supports manual editing with millisecond offsets.",
    st_p1_t: "OKLCH Dynamic Palette",
    st_p1_d: "Every track paints its own fluid gradient sky.",
    st_p2_t: "Multi-Source Lyrics",
    st_p2_d: "CC Subtitles · LRCLIB · Netease · Local LRC.",
    st_p3_t: "Luminous Silk Timeline",
    st_p3_d: "Scrub smoothly or click to jump by timecode.",
    st_p4_t: "60Hz Live Spectrum",
    st_p4_d: "Binary IPC straight to Canvas with minimal overhead.",
    th_eyebrow: "Theme Studio & Plugins",
    th_title: "Glass shaped by your taste.",
    th_sub:
      "Five curated dark and light themes sync live across the main window, tray popup, and performance monitor. Share .sonora-theme.json packs or install community themes straight from GitHub.",
    th_tab_gallery: "Glass Themes",
    th_tab_studio: "Studio & Plugin Hub",
    th_reg_title: "Official Community Theme Packs",
    th_reg_link: "Plugin spec & submission guide →",
    dl_eyebrow: "Get Sonora",
    dl_title: "Ready for your desktop.",
    dl_sub:
      "Native installers built by GitHub Actions with SHA-256 checksums for every artifact.",
    dl_recommended: "Recommended",
    dl_win_meta: "Windows 10 / 11 · x64",
    dl_win_setup: "Download Installer (.exe)",
    dl_win_zip: "Portable Archive (.zip)",
    dl_win_note: "Installer verifies Sonora update signatures. Portable build requires WebView2.",
    dl_mac_meta: "Apple Silicon · ARM64",
    dl_mac_zip: "Download App (.zip)",
    dl_mac_all: "View all macOS builds →",
    dl_mac_note: "Integrates OS Keychain, Now Playing, and native vibrancy.",
    dl_linux_meta: "Ubuntu 24.04+ · amd64",
    dl_linux_deb: "Download Debian (.deb)",
    dl_sums: "SHA-256 Checksums →",
    dl_linux_note: "Requires WebKitGTK 4.1, ALSA, D-Bus, and Secret Service.",
    dl_verify_label: "Verify Integrity (SHA-256)",
    faq_eyebrow: "FAQ",
    faq_title: "Everything you may wonder.",
    q1: "Is Sonora free and open source?",
    a1: "Yes. Sonora is completely free under the MIT license. Source code and every release artifact are hosted on GitHub at PushTracer/Sonora.",
    q2: "Are my Bilibili credentials safe?",
    a2: "Credentials (SESSDATA, bili_jct, refresh_token) are stored exclusively in your operating system keychain — never in SQLite and never exposed to frontend JavaScript.",
    q3: "What is timecode clipping?",
    a3: "Many Bilibili music videos include intros or talking segments. Visually trim one or more kept ranges per track or part, skip non-music sections automatically, and share clips as files.",
    q4: "Which platforms and update methods are supported?",
    a4: "Windows x64 (installer and portable ZIP), Linux amd64 (.deb), and macOS ARM64 (.zip). The Windows installer supports signed in-app updates with explicit user confirmation.",
    q5: "How do I install or create community themes?",
    a5: "Open Theme Studio from the sidebar to browse and install themes, add a GitHub repo (owner/repo) or registry.json source, or import a local .sonora-theme.json file. Custom CSS and wallpapers are sanitized automatically.",
    footer_tag: "Crafted with Rust, Glass, and Quiet Sound.",
    foot_themes: "Themes",
    foot_contrib: "Contributing",
    foot_issues: "Issues",
  };

  const FALLBACK_THEMES = [
    { id: "cyber-neon", name: "赛博霓虹", description: "霓虹洋红与电光青蓝交织的赛博夜色玻璃", appearance: "dark", preview_colors: ["#0e091a", "#f43f5e", "#22d3ee"] },
    { id: "kyoto-paper", name: "京都和纸", description: "温润米白和纸底色与朱印红点缀，柔和护眼亮色", appearance: "light", preview_colors: ["#f6f2ea", "#d9483b", "#3b5bdb"] },
    { id: "midnight-violet", name: "午夜鸢尾", description: "静谧午夜紫晶玻璃与兰花微光，适合深夜聆听", appearance: "dark", preview_colors: ["#120f24", "#a78bfa", "#e879f9"] },
    { id: "matcha-mist", name: "宇治晨雾", description: "清透鼠尾草抹茶白玻璃，清新自然的昼光质感", appearance: "light", preview_colors: ["#eff5f0", "#2f855a", "#38a169"] },
    { id: "sunset-synth", name: "落日余晖", description: "珊瑚橘与暮紫渐变天幕，温暖浪漫的黄昏播放器", appearance: "dark", preview_colors: ["#1f121d", "#fb7185", "#f59e0b"] },
  ];

  // Store original Chinese strings
  const zhStrings = {};
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    zhStrings[el.getAttribute("data-i18n")] = el.textContent.trim();
  });

  let currentLang = "zh";
  const langBtn = document.getElementById("lang-toggle");

  function applyLang(lang) {
    currentLang = lang;
    document.documentElement.lang = lang === "en" ? "en" : "zh-CN";
    if (langBtn) langBtn.textContent = lang === "en" ? "中" : "EN";
    document.querySelectorAll("[data-i18n]").forEach((el) => {
      const key = el.getAttribute("data-i18n");
      const text = lang === "en" ? I18N_EN[key] : zhStrings[key];
      if (text) el.textContent = text;
    });
    updateHeroVersionText();
    renderCommunityThemes(cachedThemes);
  }

  if (langBtn) {
    langBtn.addEventListener("click", () => {
      applyLang(currentLang === "zh" ? "en" : "zh");
    });
  }

  // Appearance toggle (light / dark)
  const themeBtn = document.getElementById("theme-toggle");
  if (themeBtn) {
    themeBtn.addEventListener("click", () => {
      const next = document.documentElement.dataset.theme === "dark" ? "light" : "dark";
      document.documentElement.dataset.theme = next;
      try {
        localStorage.setItem("sonora.site.theme", next);
      } catch {
        // ignore storage errors
      }
    });
  }

  // OS detection & recommended download highlight
  function detectOS() {
    const ua = navigator.userAgent.toLowerCase();
    if (ua.includes("mac")) return "macos";
    if (ua.includes("linux") && !ua.includes("android")) return "linux";
    return "windows";
  }

  const visitorOS = detectOS();
  document.querySelectorAll(".dl-card").forEach((card) => {
    card.classList.toggle("is-recommended", card.getAttribute("data-os") === visitorOS);
  });

  // Segmented theme showcase tabs
  document.querySelectorAll("[data-showcase-tab]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = btn.getAttribute("data-showcase-tab");
      document.querySelectorAll("[data-showcase-tab]").forEach((b) => {
        const active = b === btn;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-selected", String(active));
      });
      document.querySelectorAll("[data-showcase-panel]").forEach((panel) => {
        const match = panel.getAttribute("data-showcase-panel") === target;
        panel.hidden = !match;
        panel.classList.toggle("is-active", match);
      });
    });
  });

  // Scroll reveal
  const reveals = document.querySelectorAll(".reveal");
  if ("IntersectionObserver" in window) {
    const io = new IntersectionObserver(
      (entries) => {
        entries.forEach((e) => {
          if (e.isIntersecting) {
            e.target.classList.add("is-visible");
            io.unobserve(e.target);
          }
        });
      },
      { threshold: 0.12, rootMargin: "0px 0px -30px 0px" }
    );
    reveals.forEach((el) => io.observe(el));
  } else {
    reveals.forEach((el) => el.classList.add("is-visible"));
  }

  // Community theme registry cards
  let cachedThemes = FALLBACK_THEMES;
  function renderCommunityThemes(list) {
    const host = document.getElementById("community-themes");
    if (!host) return;
    host.textContent = "";
    list.forEach((t) => {
      const tile = document.createElement("div");
      tile.className = "theme-tile";

      const swatch = document.createElement("div");
      swatch.className = "theme-swatch";
      const colors = t.preview_colors || ["#111", "#6c8bff", "#38bdf8"];
      swatch.style.background = `linear-gradient(135deg, ${colors[0]} 0%, ${colors[1]} 68%, ${colors[2]} 100%)`;

      const dots = document.createElement("div");
      dots.className = "swatch-dots";
      colors.forEach((c) => {
        const dot = document.createElement("i");
        dot.style.background = c;
        dots.appendChild(dot);
      });

      const badge = document.createElement("span");
      badge.className = `swatch-badge${t.appearance === "light" ? " light" : ""}`;
      badge.textContent =
        t.appearance === "light"
          ? currentLang === "en" ? "Light" : "亮色"
          : currentLang === "en" ? "Dark" : "暗色";

      swatch.appendChild(dots);
      swatch.appendChild(badge);

      const title = document.createElement("strong");
      title.textContent = t.name;

      const desc = document.createElement("p");
      desc.textContent = t.description;

      tile.appendChild(swatch);
      tile.appendChild(title);
      tile.appendChild(desc);
      host.appendChild(tile);
    });
  }

  renderCommunityThemes(FALLBACK_THEMES);
  fetch("./assets/registry.json")
    .then((r) => (r.ok ? r.json() : null))
    .then((data) => {
      if (data && Array.isArray(data.themes) && data.themes.length > 0) {
        cachedThemes = data.themes;
        renderCommunityThemes(cachedThemes);
      }
    })
    .catch(() => {});

  // Hydrate latest release links & sizes from GitHub API
  let latestTag = "v1.0.2";
  function updateHeroVersionText() {
    const pill = document.getElementById("hero-version");
    if (!pill) return;
    pill.textContent =
      currentLang === "en"
        ? `${latestTag} Now Available · MIT Open Source`
        : `${latestTag} 现已发布 · MIT 开源`;
  }

  function fmtSize(bytes) {
    if (!bytes || bytes <= 0) return "";
    return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  }

  fetch(`https://api.github.com/repos/${REPO}/releases/latest`)
    .then((r) => (r.ok ? r.json() : null))
    .then((rel) => {
      if (!rel || !rel.tag_name) return;
      latestTag = rel.tag_name;
      updateHeroVersionText();

      const assets = Array.isArray(rel.assets) ? rel.assets : [];
      const find = (re) => assets.find((a) => re.test(a.name));

      const winSetup = find(/windows-x64-setup\.exe$/i);
      const winZip = find(/windows-x64\.zip$/i);
      const macZip = find(/macos-.*\.zip$/i);
      const linuxDeb = find(/linux-amd64\.deb$/i);
      const sums = find(/^SHA256SUMS-.*\.txt$/i);

      if (winSetup) {
        const el = document.getElementById("dl-win-setup");
        const sz = document.getElementById("dl-win-setup-size");
        if (el) el.href = winSetup.browser_download_url;
        if (sz) sz.textContent = fmtSize(winSetup.size);
      }
      if (winZip) {
        const el = document.getElementById("dl-win-zip");
        const sz = document.getElementById("dl-win-zip-size");
        if (el) el.href = winZip.browser_download_url;
        if (sz) sz.textContent = fmtSize(winZip.size);
      }
      if (macZip) {
        const el = document.getElementById("dl-mac-zip");
        const sz = document.getElementById("dl-mac-zip-size");
        if (el) el.href = macZip.browser_download_url;
        if (sz) sz.textContent = fmtSize(macZip.size);
      }
      if (linuxDeb) {
        const el = document.getElementById("dl-linux-deb");
        const sz = document.getElementById("dl-linux-deb-size");
        if (el) el.href = linuxDeb.browser_download_url;
        if (sz) sz.textContent = fmtSize(linuxDeb.size);
      }
      if (sums) {
        const el = document.getElementById("dl-checksums");
        if (el) el.href = sums.browser_download_url;
      }

      const heroBtn = document.getElementById("hero-download-btn");
      if (heroBtn) {
        heroBtn.href = "#download";
      }
    })
    .catch(() => {
      const el = document.getElementById("dl-checksums");
      if (el) el.href = RELEASE_PAGE;
    });
})();
