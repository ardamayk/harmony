// Checks a running Web Client over the Chrome DevTools Protocol: the session
// cookie's flags, memory after visiting the main pages many times (a leak
// keeps growing), layout work and layout shifts per page change, and memory
// while a Track plays. Fails on a budget miss.
//
// Run against a built Music Server with real media, for example
//   CDP_BASE_URL=http://127.0.0.1:8097 node web/scripts/cdp-check.ts
// CDP_USERNAME / CDP_PASSWORD sign in when the Music Server asks. Audio is
// muted. Local only: nothing is sent anywhere.
import { existsSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { type CDPSession, chromium, type Page } from "@playwright/test";

const BASE_URL = process.env.CDP_BASE_URL ?? "http://127.0.0.1:8097";
const ROUNDS = Number(process.env.CDP_ROUNDS ?? 10);
const PAGES = ["Albums", "Artists", "Genres", "Tracks", "Playlists", "Home"];
/** Growth of the JS heap after GC between round 2 and the last round. */
const HEAP_GROWTH_BUDGET_MB = 2;
const LAYOUT_SHIFT_BUDGET = 0.1;
const PAGE_CHANGE_BUDGET_MS = 500;

type Metrics = Record<string, number>;
const failures: string[] = [];
const check = (ok: boolean, message: string) => {
	console.log(`${ok ? "  ok  " : "  FAIL"} ${message}`);
	if (!ok) failures.push(message);
};

async function metrics(cdp: CDPSession): Promise<Metrics> {
	const { metrics } = await cdp.send("Performance.getMetrics");
	return Object.fromEntries(metrics.map((m) => [m.name, m.value]));
}

async function settledHeap(cdp: CDPSession) {
	await cdp.send("HeapProfiler.collectGarbage");
	await cdp.send("HeapProfiler.collectGarbage");
	return metrics(cdp);
}

/** Detached DOM nodes still referenced from JavaScript: the classic SPA leak. */
async function detachedNodes(cdp: CDPSession): Promise<number | undefined> {
	try {
		const { detachedNodes } = (await cdp.send(
			"DOM.getDetachedDomNodes" as never,
		)) as { detachedNodes: unknown[] };
		return detachedNodes.length;
	} catch {
		return undefined;
	}
}

async function visit(page: Page, name: string) {
	await page.getByRole("link", { name, exact: true }).first().click();
	await page.waitForLoadState("networkidle");
}

/** CHROME_PATH, else the newest Chromium Playwright installed. */
function chromePath(): string | undefined {
	if (process.env.CHROME_PATH) return process.env.CHROME_PATH;
	const cache = join(homedir(), ".cache/ms-playwright");
	if (!existsSync(cache)) return undefined;
	const chromium = readdirSync(cache)
		.filter((name) => /^chromium-\d+$/.test(name))
		.sort()
		.at(-1);
	const binary = chromium && join(cache, chromium, "chrome-linux64/chrome");
	return binary && existsSync(binary) ? binary : undefined;
}

const browser = await chromium.launch({
	executablePath: chromePath(),
	args: ["--mute-audio"],
});
try {
	const context = await browser.newContext({
		viewport: { width: 1440, height: 900 },
	});
	const page = await context.newPage();
	const cdp = await context.newCDPSession(page);
	await cdp.send("Performance.enable");
	await cdp.send("DOM.enable");
	await page.addInitScript(() => {
		const shifts: number[] = [];
		(window as unknown as { __shifts: number[] }).__shifts = shifts;
		new PerformanceObserver((list) => {
			for (const entry of list.getEntries() as (PerformanceEntry & {
				value: number;
				hadRecentInput: boolean;
			})[]) {
				if (!entry.hadRecentInput) shifts.push(entry.value);
			}
		}).observe({ type: "layout-shift", buffered: true });
	});

	await page.goto(`${BASE_URL}/`);
	const username = page.getByRole("textbox", { name: "Username" });
	const albums = page.getByRole("link", { name: "Albums", exact: true });
	await albums.or(username).first().waitFor();
	if (await username.isVisible()) {
		await username.fill(process.env.CDP_USERNAME ?? "demo");
		await page
			.getByRole("textbox", { name: "Password" })
			.fill(process.env.CDP_PASSWORD ?? "demo");
		await page.getByRole("button", { name: "Sign in" }).click();
	}
	await page.getByRole("link", { name: "Albums", exact: true }).waitFor();

	console.log("Session cookie");
	const { cookies } = await cdp.send("Network.getCookies");
	if (cookies.length === 0) {
		console.log("  --   no cookies (the Music Server runs without sign-in)");
	}
	for (const cookie of cookies) {
		check(cookie.httpOnly, `${cookie.name}: HttpOnly, out of reach of scripts`);
		check(
			cookie.sameSite === "Lax" || cookie.sameSite === "Strict",
			`${cookie.name}: SameSite ${cookie.sameSite ?? "unset"}`,
		);
		// Over plain http to 127.0.0.1 Secure cannot be set; behind TLS it must be.
		if (BASE_URL.startsWith("https:")) {
			check(cookie.secure, `${cookie.name}: Secure`);
		}
	}
	const scriptCookies = await page.evaluate(() => document.cookie);
	check(scriptCookies === "", `document.cookie is empty ("${scriptCookies}")`);

	console.log(`Page changes, ${ROUNDS} rounds of ${PAGES.join(", ")}`);
	const durations: Record<string, number[]> = {};
	const layouts: Record<string, number[]> = {};
	let afterWarmUp: Metrics | undefined;
	let detachedAfterWarmUp: number | undefined;
	for (let round = 1; round <= ROUNDS; round += 1) {
		for (const name of PAGES) {
			const before = await metrics(cdp);
			const started = performance.now();
			await visit(page, name);
			const after = await metrics(cdp);
			(durations[name] ??= []).push(performance.now() - started);
			(layouts[name] ??= []).push(after.LayoutCount - before.LayoutCount);
		}
		if (round === 2) {
			afterWarmUp = await settledHeap(cdp);
			detachedAfterWarmUp = await detachedNodes(cdp);
		}
	}
	const end = await settledHeap(cdp);
	const detachedAtEnd = await detachedNodes(cdp);
	const median = (values: number[]) =>
		[...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
	for (const name of PAGES) {
		const ms = median(durations[name]);
		check(
			ms <= PAGE_CHANGE_BUDGET_MS,
			`${name}: ${ms.toFixed(0)} ms to settle (median), ${median(layouts[name])} layouts`,
		);
	}
	const shift = await page.evaluate(() =>
		(window as unknown as { __shifts: number[] }).__shifts.reduce(
			(sum, value) => sum + value,
			0,
		),
	);
	check(
		shift <= LAYOUT_SHIFT_BUDGET,
		`layout shift over all page changes ${shift.toFixed(3)} (budget ${LAYOUT_SHIFT_BUDGET})`,
	);

	const mb = (bytes: number) => bytes / 1024 / 1024;
	const warm = afterWarmUp as Metrics;
	const growth = mb(end.JSHeapUsedSize - warm.JSHeapUsedSize);
	check(
		growth <= HEAP_GROWTH_BUDGET_MB,
		`JS heap after GC ${mb(warm.JSHeapUsedSize).toFixed(1)} → ${mb(end.JSHeapUsedSize).toFixed(1)} MB over ${ROUNDS - 2} rounds`,
	);
	check(
		end.Nodes <= warm.Nodes * 1.1,
		`DOM nodes ${warm.Nodes} → ${end.Nodes}`,
	);
	check(
		end.JSEventListeners <= warm.JSEventListeners * 1.1,
		`event listeners ${warm.JSEventListeners} → ${end.JSEventListeners}`,
	);
	check(
		end.Documents <= warm.Documents,
		`documents ${warm.Documents} → ${end.Documents}`,
	);
	if (detachedAtEnd !== undefined && detachedAfterWarmUp !== undefined) {
		check(
			detachedAtEnd <= detachedAfterWarmUp + 50,
			`detached DOM nodes ${detachedAfterWarmUp} → ${detachedAtEnd}`,
		);
	}

	console.log("Playback, 30 s");
	await visit(page, "Albums");
	// An album page is /library/<album ID>.
	await page
		.locator("a[href^='/library/']")
		.filter({ hasText: /\S/ })
		.and(
			page.locator(
				"a:not([href^='/library/albums']):not([href^='/library/artists']):not([href^='/library/genres']):not([href^='/library/tracks'])",
			),
		)
		.first()
		.click();
	await page.waitForLoadState("networkidle");
	// The album's own Play, not the player bar's.
	const play = page
		.getByRole("button", { name: /^play/i })
		.and(page.locator(":not([data-player-control])"))
		.filter({ visible: true })
		.first();
	if (
		await play.waitFor({ timeout: 10_000 }).then(
			() => true,
			() => false,
		)
	) {
		await play.click();
		// The first seconds load the Track's waveform and queue once.
		await page.waitForTimeout(5_000);
		const start = await settledHeap(cdp);
		await page.waitForTimeout(30_000);
		const playing = await settledHeap(cdp);
		// The player's audio element is not in the document; its Pause button is.
		const isPlaying = await page
			.locator('[data-player-control][aria-label="Pause"]')
			.isVisible();
		check(isPlaying, "a Track is playing");
		check(
			mb(playing.JSHeapUsedSize - start.JSHeapUsedSize) <= 1,
			`JS heap while playing ${mb(start.JSHeapUsedSize).toFixed(1)} → ${mb(playing.JSHeapUsedSize).toFixed(1)} MB`,
		);
		console.log(
			`  --   ${(playing.TaskDuration - start.TaskDuration).toFixed(2)} s of main-thread work in 30 s, ${playing.LayoutCount - start.LayoutCount} layouts`,
		);
	} else {
		check(false, "no Play button on the album page");
	}
} finally {
	await browser.close();
}

if (failures.length > 0) {
	console.error(`\n${failures.length} check(s) failed.`);
	process.exit(1);
}
