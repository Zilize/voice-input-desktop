import fs from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve("test-results/screenshots");

test.beforeAll(() => {
  fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
});

test("SettingsPage renders frameless custom window, hover tooltips, Bailian Base URL, and OpenRouter compatibility", async ({
  page,
}) => {
  await page.setViewportSize({ width: 540, height: 640 });
  await page.goto("/#/settings");

  // 1. Custom frameless window + titlebar controls + quiet layout (no Workspace ID, no noisy inline guide)
  await expect(page.getByTestId("settings-window")).toBeVisible();
  await expect(page.getByTestId("custom-titlebar")).toBeVisible();
  await expect(page.getByRole("button", { name: "最小化" })).toBeVisible();
  await expect(page.getByRole("button", { name: "关闭窗口" })).toBeVisible();
  await expect(page.getByText("Workspace ID")).toHaveCount(0);

  const pinButton = page.getByRole("button", { name: "窗口置顶" });
  await expect(pinButton).toHaveAttribute("aria-pressed", "false");
  await pinButton.click();
  await expect(pinButton).toHaveAttribute("aria-pressed", "true");
  await pinButton.click();
  await expect(pinButton).toHaveAttribute("aria-pressed", "false");

  const statusToggle = page.getByRole("button", { name: "未配置" });
  await expect(statusToggle).toBeDisabled();
  await expect(page.getByRole("button", { name: "测试连接" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "保存并启用" })).toBeDisabled();

  await page.screenshot({
    path: path.join(SCREENSHOT_DIR, "01-settings-frameless-clean.png"),
  });

  // 2. Hover tooltip reveals usage guide on demand without cluttering the page
  const helpButton = page.getByRole("button", { name: "使用说明" });
  await helpButton.hover();
  await expect(page.getByRole("tooltip")).toBeVisible();
  await expect(page.getByRole("tooltip")).toContainText("快捷使用");
  await expect(page.getByRole("tooltip")).toContainText("Enter");
  await page.screenshot({
    path: path.join(SCREENSHOT_DIR, "02-settings-hover-tooltip.png"),
  });
  await page.mouse.move(10, 10);
  await expect(page.getByRole("tooltip")).toHaveCount(0);

  // 3. Bailian Base URL quick-switch + API Key (no Workspace ID required)
  const baseUrlInput = page.getByLabel("Base URL", { exact: true });
  await expect(baseUrlInput).toHaveValue(
    "https://dashscope.aliyuncs.com/compatible-mode/v1",
  );
  await page.getByRole("button", { name: "新加坡" }).click();
  await expect(baseUrlInput).toHaveValue(
    "https://dashscope-intl.aliyuncs.com/compatible-mode/v1",
  );

  const keyInput = page.getByLabel("API Key", { exact: true });
  await keyInput.fill("sk-bailian-test-1234567890abcd");
  await expect(keyInput).toHaveAttribute("type", "password");
  await page.getByRole("button", { name: "切换密钥可见性" }).click();
  await expect(keyInput).toHaveAttribute("type", "text");

  await page.getByRole("button", { name: "模拟音频" }).click();
  await expect(page.getByLabel("模拟音频路径")).toBeVisible();

  await page.getByRole("button", { name: "测试连接" }).click();
  await expect(page.getByText(/阿里云百炼 识别与润色参数校验通过/)).toBeVisible();

  await page.getByRole("button", { name: "保存并启用" }).click();
  await expect(page.getByRole("button", { name: "运行中" })).toBeEnabled();
  await expect(page.getByText("sk-b••••abcd")).toBeVisible();

  // Pause & resume service via titlebar status pill
  await page.getByRole("button", { name: "运行中" }).click();
  await expect(page.getByRole("button", { name: "已暂停" })).toBeVisible();
  await page.getByRole("button", { name: "已暂停" }).click();
  await expect(page.getByRole("button", { name: "运行中" })).toBeVisible();

  // 4. Switch to OpenRouter provider -> auto-fills OpenRouter Base URL & models, requires OpenRouter key
  await page.getByRole("button", { name: "OpenRouter" }).click();
  await expect(baseUrlInput).toHaveValue("https://openrouter.ai/api/v1");
  await expect(page.getByRole("button", { name: "测试连接" })).toBeDisabled();

  await page.getByRole("button", { name: "高级设置" }).click();
  await expect(page.getByLabel("识别模型", { exact: true })).toHaveValue(
    "openai/gpt-4o-mini-transcribe",
  );
  await expect(page.getByLabel("润色模型", { exact: true })).toHaveValue(
    "openai/gpt-4o-mini",
  );

  await keyInput.fill("sk-or-v1-test-99998888wxyz");
  await page.getByRole("button", { name: "测试连接" }).click();
  await expect(page.getByText(/OpenRouter 识别与润色参数校验通过/)).toBeVisible();

  await page.getByRole("button", { name: "保存并启用" }).click();
  await expect(page.getByText("sk-o••••wxyz")).toBeVisible();

  await page.screenshot({
    path: path.join(SCREENSHOT_DIR, "03-settings-openrouter-configured.png"),
  });
});

test("Token Audit tab provides exact per-model breakdown, drill-down, key quota reconciliation, export, and clear", async ({
  page,
}) => {
  await page.setViewportSize({ width: 560, height: 660 });
  await page.goto("/#/settings");

  // Configure OpenRouter and run a connection test so two probe entries are audited live.
  await page.getByRole("button", { name: "OpenRouter" }).click();
  await page.getByLabel("API Key", { exact: true }).fill("sk-or-v1-audit-demo-123456");
  await page.getByRole("button", { name: "测试连接" }).click();
  await expect(page.getByText(/OpenRouter 识别与润色参数校验通过/)).toBeVisible();
  await page.getByRole("button", { name: "保存并启用" }).click();

  // Switch to Token Audit tab.
  await page.getByRole("tab", { name: "Token 审计" }).click();
  await expect(page.getByTestId("token-audit-panel")).toBeVisible();
  await expect(page.getByTestId("audit-total-tokens")).toHaveText("1,457");
  await expect(page.getByTestId("audit-request-count")).toContainText("7 次");

  // OpenRouter Key live quota reconciliation bar.
  await expect(page.getByTestId("openrouter-key-bar")).toBeVisible();
  await page.getByRole("button", { name: "核对额度" }).click();
  await expect(page.getByTestId("openrouter-key-bar")).toContainText("今日 $0.0420");
  await expect(page.getByTestId("openrouter-key-bar")).toContainText("本月 $1.25");
  await expect(page.getByTestId("openrouter-key-bar")).toContainText("剩余 $18.75 / $20.00");

  await page.screenshot({
    path: path.join(SCREENSHOT_DIR, "05-settings-token-audit.png"),
  });

  // Excluding connection tests hides the two newly recorded probe entries.
  await page.getByRole("button", { name: "含测试" }).click();
  await expect(page.getByTestId("audit-request-count")).toContainText("5 次");
  await expect(page.getByTestId("audit-total-tokens")).toHaveText("1,429");
  await page.getByRole("button", { name: "含测试" }).click();
  await expect(page.getByTestId("audit-request-count")).toContainText("7 次");

  // Drill down into openai/gpt-4o-mini model card and inspect per-call reconciliation tooltip.
  const gptMiniCard = page
    .getByTestId("audit-model-card")
    .filter({ hasText: /^.*openai\/gpt-4o-mini(?!-transcribe)/ })
    .first();
  await gptMiniCard.click();
  await expect(page.getByTestId("audit-request-count")).toContainText("2 次");
  await expect(page.getByTestId("audit-entry-row")).toHaveCount(2);

  const detailBtn = page
    .getByTestId("audit-entry-row")
    .first()
    .getByRole("button", { name: "查看调用对账详情" });
  await detailBtn.hover();
  await expect(page.getByRole("tooltip")).toBeVisible();
  await expect(page.getByRole("tooltip")).toContainText("Request ID:");
  await expect(page.getByRole("tooltip")).toContainText("Session:");
  await page.waitForTimeout(130);
  await page.screenshot({
    path: path.join(SCREENSHOT_DIR, "06-settings-token-audit-drilldown.png"),
  });
  await page.mouse.move(10, 10);

  // Clear model drill-down and filter by Bailian provider (no USD returned).
  await page.getByLabel("筛选服务商").selectOption("bailian");
  await expect(page.getByTestId("audit-exact-cost")).toHaveText("—");
  await expect(page.getByText("上游未返 USD")).toBeVisible();
  await page.getByLabel("筛选服务商").selectOption("all");

  // Export CSV and JSON and verify exact BOM + model fields.
  await page.getByRole("button", { name: "CSV" }).click();
  await expect(page.getByText(/已导出 CSV/)).toBeVisible();
  const csvExport = await page.evaluate(
    () =>
      (
        window as unknown as {
          __VOICE_INPUT_LAST_EXPORT__?: { filename: string; content: string };
        }
      ).__VOICE_INPUT_LAST_EXPORT__,
  );
  expect(csvExport?.filename).toMatch(/^voice-input-token-audit-\d{8}\.csv$/);
  expect(csvExport?.content.startsWith("\uFEFF")).toBe(true);
  expect(csvExport?.content).toContain("openai/gpt-4o-mini-transcribe");
  expect(csvExport?.content).toContain("gen-1735280102-a9f3");

  await page.getByRole("button", { name: "JSON" }).click();
  await expect(page.getByText(/已导出 JSON/)).toBeVisible();

  // Two-step inline clear confirmation.
  await page.getByRole("button", { name: "清空" }).click();
  await page.getByRole("button", { name: "取消" }).click();
  await expect(page.getByTestId("audit-request-count")).toContainText("7 次");

  await page.getByRole("button", { name: "清空" }).click();
  await page.getByRole("button", { name: "确认清空" }).click();
  await expect(page.getByTestId("audit-empty-state")).toBeVisible();
  await expect(page.getByText("已清空本地审计记录")).toBeVisible();
});

test("OrbPage renders audio-reactive concentric ripples and fires fade-out-done callback once", async ({
  page,
}) => {
  await page.setViewportSize({ width: 220, height: 220 });

  // Install deterministic Tauri event bridge before page scripts run.
  await page.addInitScript(() => {
    const bridge = {
      stateListeners: [] as Array<(p: unknown) => void>,
      levelListeners: [] as Array<(l: number) => void>,
      fadeOutDoneCount: 0,
      previewCalls: 0,
      emitOrbState(payload: unknown) {
        for (const fn of this.stateListeners) fn(payload);
      },
      emitAudioLevel(level: number) {
        for (const fn of this.levelListeners) fn(level);
      },
    };
    (window as unknown as Record<string, unknown>).__VOICE_INPUT_TEST_BRIDGE__ =
      bridge;
  });

  await page.goto("/#/orb");

  const orbRoot = page.getByTestId("orb-root");
  await expect(orbRoot).toHaveAttribute("data-visible", "false");

  await page.waitForFunction(() => {
    const b = (
      window as unknown as {
        __VOICE_INPUT_TEST_BRIDGE__: { stateListeners: unknown[] };
      }
    ).__VOICE_INPUT_TEST_BRIDGE__;
    return b.stateListeners.length > 0;
  });

  // 1. Trigger Show + Listening -> fade-in to opacity 1
  await page.evaluate(() => {
    const b = (
      window as unknown as {
        __VOICE_INPUT_TEST_BRIDGE__: {
          emitOrbState: (p: unknown) => void;
          emitAudioLevel: (l: number) => void;
        };
      }
    ).__VOICE_INPUT_TEST_BRIDGE__;
    b.emitOrbState({ kind: "show" });
    b.emitOrbState({ kind: "listening" });
  });

  await expect(orbRoot).toHaveAttribute("data-visible", "true");
  await page.waitForTimeout(260);
  const shownOpacity = await orbRoot.evaluate((el) =>
    Number(getComputedStyle(el).opacity),
  );
  expect(shownOpacity).toBeGreaterThan(0.95);

  // 2. Drive high-amplitude audio frames and verify concentric ripple pixels appear outside core circle
  for (const level of [0.35, 0.72, 0.94, 0.85, 0.68]) {
    await page.evaluate((lvl) => {
      const b = (
        window as unknown as {
          __VOICE_INPUT_TEST_BRIDGE__: { emitAudioLevel: (l: number) => void };
        }
      ).__VOICE_INPUT_TEST_BRIDGE__;
      b.emitAudioLevel(lvl);
    }, level);
    await page.waitForTimeout(90);
  }

  const outerRipplePixels = await page.evaluate(() => {
    const canvas = document.querySelector<HTMLCanvasElement>(
      '[data-testid="orb-canvas"]',
    );
    if (!canvas) return 0;
    const ctx = canvas.getContext("2d");
    if (!ctx) return 0;
    const { width, height } = canvas;
    const cx = width / 2;
    const cy = height / 2;
    const dpr = width / 160;
    const innerR = 31 * dpr;
    const outerR = 78 * dpr;
    const data = ctx.getImageData(0, 0, width, height).data;
    let lit = 0;
    for (let y = 0; y < height; y += 1) {
      for (let x = 0; x < width; x += 1) {
        const dist = Math.hypot(x - cx, y - cy);
        if (dist >= innerR && dist <= outerR) {
          const alpha = data[(y * width + x) * 4 + 3];
          if (alpha > 10) lit += 1;
        }
      }
    }
    return lit;
  });
  expect(outerRipplePixels).toBeGreaterThan(80);
  await page.screenshot({
    path: path.join(SCREENSHOT_DIR, "04-orb-listening-ripples.png"),
  });

  // 3. Polishing state shows rotating SVG arc
  await page.evaluate(() => {
    (
      window as unknown as {
        __VOICE_INPUT_TEST_BRIDGE__: { emitOrbState: (p: unknown) => void };
      }
    ).__VOICE_INPUT_TEST_BRIDGE__.emitOrbState({ kind: "polishing" });
  });
  await expect(orbRoot).toHaveAttribute("data-mode", "polishing");
  await expect(page.locator(".orb-spinner")).toBeVisible();

  // 4. Fallback toast renders cleanly
  await page.evaluate(() => {
    (
      window as unknown as {
        __VOICE_INPUT_TEST_BRIDGE__: { emitOrbState: (p: unknown) => void };
      }
    ).__VOICE_INPUT_TEST_BRIDGE__.emitOrbState({
      kind: "fallback",
      message: "已复制到剪贴板",
    });
  });
  await expect(page.getByText("已复制到剪贴板")).toBeVisible();

  // 5. Hide triggers smooth fade-out and notifies Rust backend exactly once
  await page.evaluate(() => {
    (
      window as unknown as {
        __VOICE_INPUT_TEST_BRIDGE__: { emitOrbState: (p: unknown) => void };
      }
    ).__VOICE_INPUT_TEST_BRIDGE__.emitOrbState({ kind: "hide" });
  });
  await expect(orbRoot).toHaveAttribute("data-visible", "false");
  await page.waitForTimeout(350);

  const fadeOutState = await page.evaluate(() => {
    const el = document.querySelector('[data-testid="orb-root"]')!;
    const b = (
      window as unknown as {
        __VOICE_INPUT_TEST_BRIDGE__: { fadeOutDoneCount: number };
      }
    ).__VOICE_INPUT_TEST_BRIDGE__;
    return {
      opacity: Number(getComputedStyle(el).opacity),
      fadeOutDoneCount: b.fadeOutDoneCount,
    };
  });
  expect(fadeOutState.opacity).toBeLessThan(0.05);
  expect(fadeOutState.fadeOutDoneCount).toBe(1);
});
