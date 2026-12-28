(() => {
  "use strict";
  document.documentElement.classList.add("js");

  // Sticky navbar hairline on scroll
  const header = document.getElementById("site-header");
  if (header) {
    const updateHeader = () => {
      header.classList.toggle("scrolled", window.scrollY > 12);
    };
    updateHeader();
    window.addEventListener("scroll", updateHeader, { passive: true });
  }

  // Mobile navigation toggle
  const navToggle = document.getElementById("nav-toggle");
  const navLinks = document.getElementById("nav-links");
  if (navToggle && navLinks) {
    navToggle.addEventListener("click", () => {
      const open = navLinks.classList.toggle("open");
      navToggle.setAttribute("aria-expanded", String(open));
    });

    navLinks.querySelectorAll("a").forEach((link) => {
      link.addEventListener("click", () => {
        navLinks.classList.remove("open");
        navToggle.setAttribute("aria-expanded", "false");
      });
    });
  }

  // Interactive code showcase tabs
  const tabs = Array.from(document.querySelectorAll(".code-tab"));
  const panels = Array.from(document.querySelectorAll(".code-panel"));

  function activateTab(tab) {
    const targetId = `panel-${tab.dataset.tab}`;
    tabs.forEach((t) => {
      const selected = t === tab;
      t.classList.toggle("active", selected);
      t.setAttribute("aria-selected", String(selected));
    });
    panels.forEach((panel) => {
      const active = panel.id === targetId;
      panel.classList.toggle("active", active);
      panel.hidden = !active;
    });
  }

  tabs.forEach((tab, idx) => {
    tab.addEventListener("click", () => activateTab(tab));
    tab.addEventListener("keydown", (e) => {
      if (e.key === "ArrowRight") {
        const next = tabs[(idx + 1) % tabs.length];
        next.focus();
        activateTab(next);
      } else if (e.key === "ArrowLeft") {
        const prev = tabs[(idx - 1 + tabs.length) % tabs.length];
        prev.focus();
        activateTab(prev);
      }
    });
  });

  // Clipboard copy helper with fallback for file:// pages
  async function copyText(text, btn) {
    let ok = false;
    if (navigator.clipboard && window.isSecureContext) {
      try {
        await navigator.clipboard.writeText(text);
        ok = true;
      } catch {
        ok = false;
      }
    }
    if (!ok) {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.setAttribute("readonly", "");
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      try {
        ok = document.execCommand("copy");
      } catch {
        ok = false;
      }
      document.body.removeChild(ta);
    }
    if (!ok || !btn) return;
    const label = btn.querySelector("span");
    const original = label ? label.textContent : "Copy";
    btn.classList.add("copied");
    if (label) label.textContent = "Copied";
    window.setTimeout(() => {
      btn.classList.remove("copied");
      if (label) label.textContent = original;
    }, 1600);
  }

  // Copy button for active code panel
  const codeCopyBtn = document.getElementById("code-copy-btn");
  if (codeCopyBtn) {
    codeCopyBtn.addEventListener("click", () => {
      const activeCode = document.querySelector(".code-panel.active pre code");
      if (activeCode) {
        copyText(activeCode.textContent || "", codeCopyBtn);
      }
    });
  }

  // Copy button for Quick Start terminal (strip prompt markers & comments)
  const termCopyBtn = document.getElementById("terminal-copy-btn");
  const termCommands = document.getElementById("terminal-commands");
  if (termCopyBtn && termCommands) {
    termCopyBtn.addEventListener("click", () => {
      const raw = (termCommands.textContent || "")
        .split("\n")
        .map((line) => line.replace(/^\s*>\s?/, ""))
        .filter((line) => line.trim() && !line.trim().startsWith("#"))
        .join("\n");
      copyText(raw, termCopyBtn);
    });
  }

  // Subtle scroll-reveal animation
  const reveals = Array.from(document.querySelectorAll(".reveal"));
  if ("IntersectionObserver" in window && !window.matchMedia("(prefers-reduced-motion: reduce)").matches) {
    const observer = new IntersectionObserver(
      (entries) => {
        entries.forEach((entry) => {
          if (entry.isIntersecting) {
            entry.target.classList.add("visible");
            observer.unobserve(entry.target);
          }
        });
      },
      { threshold: 0.1, rootMargin: "0px 0px -30px 0px" }
    );
    reveals.forEach((el) => observer.observe(el));
  } else {
    reveals.forEach((el) => el.classList.add("visible"));
  }
})();
