import fs from "node:fs";
import path from "node:path";
import { expect, test } from "@playwright/test";

const SCREENSHOT_DIR = path.resolve("test-results/screenshots");

test.beforeAll(() => {
  fs.mkdirSync(SCREENSHOT_DIR, { recursive: true });
});

test("SettingsPage enforces credential gatekeeper, saves config, and toggles service", async ({
  page,
}) => {
  await page.goto("/#/settings");

  // 1. Unconfigured gatekeeper banner & locked buttons
  await expect(page.getByText("请先配置阿里云百炼凭证后再启用。")).toBeVisible();
  const statusToggle = page.getByRole("button", { name: "未配置" });
  await expect(statusToggle).toBeDisabled();
  await expect(page.getByRole("button", { name: "测试连接" })).toBeDisabled();
  await expect(page.getByRole("button", { name: "保存并启用" })).toBeDisabled();
  await expect(page.getByText("使用说明")).toBeVisible();

  await page.screenshot({ path: path.join(SCREENSHOT_DIR, "01-settings-unconfigured.png") });

  // 2. Fill credentials, toggle key visibility, switch to simulator audio, open advanced settings
  await page.getByPlaceholder(/llm-xxxxxxxx/).fill("llm-ci-workspace-01");
  const keyInput = page.getByPlaceholder(/sk-xxxxxxxx/);
  await keyInput.fill("sk-ci-test-1234567890abcd");
  await expect(keyInput).toHaveAttribute("type", "password");
  await page.getByRole("button", { name: "切换密钥可见性" }).click();
  await expect(keyInput).toHaveAttribute("type", "text");

  await page.getByRole("button", { name: "模拟音频" }).click();
  await expect(page.getByPlaceholder("samples/demo_speech_16k_mono.wav")).toBeVisible();

  await page.getByRole("button", { name: "高级模型与保护参数" }).click();
  await expect(page.getByText("流式识别模型（ASR）")).toBeVisible();

  // 3. Test connection & Save+Enable
  await page.getByRole("button", { name: "测试连接" }).click();
  await expect(page.getByText(/校验通过/)).toBeVisible();

  await page.getByRole("button", { name: "保存并启用" }).click();
  await expect(page.getByText("已就绪 · 关闭本窗口后将静默驻留右下角托盘")).toBeVisible();
  await expect(page.getByRole("button", { name: "后台已启用" })).toBeEnabled();
  await expect(page.getByText(/sk-c••••abcd/)).toBeVisible();

  await page.screenshot({ path: path.join(SCREENSHOT_DIR, "02-settings-configured.png") });

  // 4. Pause & resume service via top-right toggle
  await page.getByRole("button", { name: "后台已启用" }).click();
  await expect(page.getByRole("button", { name: "已暂停" })).toBeVisible();
  await page.getByRole("button", { name: "已暂停" }).click();
  await expect(page.getByRole("button", { name: "后台已启用" })).toBeVisible();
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
    (window as unknown as Record<string, unknown>).__VOICE_INPUT_TEST_BRIDGE__ = bridge;
  });

  await page.goto("/#/orb");

  const orbRoot = page.getByTestId("orb-root");
  await expect(orbRoot).toHaveAttribute("data-visible", "false");

  // Wait briefly for React effect to register listeners on bridge
  await page.waitForFunction(() => {
    const b = (window as unknown as { __VOICE_INPUT_TEST_BRIDGE__: { stateListeners: unknown[] } })
      .__VOICE_INPUT_TEST_BRIDGE__;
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
  const shownOpacity = await orbRoot.evaluate((el) => Number(getComputedStyle(el).opacity));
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
    const canvas = document.querySelector<HTMLCanvasElement>('[data-testid="orb-canvas"]');
    if (!canvas) return 0;
    const ctx = canvas.getContext("2d");
    if (!ctx) return 0;
    const { width, height } = canvas;
    const cx = width / 2;
    const cy = height / 2;
    const dpr = width / 160;
    const innerR = 31 * dpr; // strictly outside 28px core circle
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
  await page.screenshot({ path: path.join(SCREENSHOT_DIR, "03-orb-listening-ripples.png") });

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
  await page.screenshot({ path: path.join(SCREENSHOT_DIR, "04-orb-polishing.png") });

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
  await page.screenshot({ path: path.join(SCREENSHOT_DIR, "05-orb-fallback-toast.png") });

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
