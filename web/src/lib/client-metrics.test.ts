import { beforeEach, describe, expect, it, vi } from "vite-plus/test";

const reportClientMetrics = vi.hoisted(() => vi.fn());

vi.mock("#/lib/api", () => ({ apiClient: { reportClientMetrics } }));
vi.mock("#/desktop/bridge", () => ({ isDesktopClient: () => true }));

describe("client metrics", () => {
	beforeEach(() => {
		vi.resetModules();
		reportClientMetrics.mockReset();
		reportClientMetrics.mockResolvedValue(undefined);
	});

	it("keeps the longest interaction", async () => {
		const { largestEventDuration } = await import("./client-metrics");

		expect(
			largestEventDuration([{ duration: 40 }, { duration: 120 }], 80),
		).toBe(120);
		expect(largestEventDuration([{ duration: 40 }], 80)).toBe(80);
	});

	it("reports what was recorded when the page hides, once", async () => {
		const { recordClientMetric, startClientMetrics } =
			await import("./client-metrics");
		vi.stubGlobal(
			"PerformanceObserver",
			class {
				static supportedEntryTypes: string[] = [];
			},
		);
		startClientMetrics();
		recordClientMetric("client.playback.start", 120);

		window.dispatchEvent(new Event("pagehide"));
		window.dispatchEvent(new Event("pagehide"));

		expect(reportClientMetrics).toHaveBeenCalledTimes(1);
		expect(reportClientMetrics.mock.calls[0][0].client).toBe("desktop");
		expect(reportClientMetrics.mock.calls[0][0].metrics).toContainEqual({
			name: "client.playback.start",
			value: 120,
		});
		vi.unstubAllGlobals();
	});

	it("stops measuring once the server refuses", async () => {
		reportClientMetrics.mockRejectedValue(new Error("not found"));
		const { recordClientMetric, startClientMetrics } =
			await import("./client-metrics");
		vi.stubGlobal(
			"PerformanceObserver",
			class {
				static supportedEntryTypes: string[] = [];
			},
		);
		startClientMetrics();
		window.dispatchEvent(new Event("pagehide"));
		await vi.waitFor(() => expect(reportClientMetrics).toHaveBeenCalledOnce());
		await Promise.resolve();

		recordClientMetric("client.playback.start", 120);
		window.dispatchEvent(new Event("pagehide"));

		expect(reportClientMetrics).toHaveBeenCalledOnce();
		vi.unstubAllGlobals();
	});

	it("times covers and Artist photos, also through the desktop proxy", async () => {
		const { imageLoadDuration } = await import("./client-metrics");
		const entry = (name: string, initiatorType = "img") => ({
			name,
			initiatorType,
			startTime: 100,
			responseEnd: 350,
		});

		expect(
			imageLoadDuration(
				entry("https://music.example/api/v1/library/albums/a1/cover"),
			),
		).toBe(250);
		expect(
			imageLoadDuration(
				entry(
					"http://127.0.0.1:43129/proxy/api/v1/library/artists/b2/photo?size=512",
				),
			),
		).toBe(250);
		expect(
			imageLoadDuration(entry("https://music.example/api/v1/library/albums")),
		).toBeUndefined();
		expect(
			imageLoadDuration(
				entry("https://music.example/api/v1/library/albums/a1/cover", "fetch"),
			),
		).toBeUndefined();
	});

	it("times Music Server calls by route, IDs replaced", async () => {
		const { apiRequestTiming } = await import("./client-metrics");
		const entry = (name: string, initiatorType = "fetch") => ({
			name,
			initiatorType,
			startTime: 10,
			responseEnd: 130,
		});

		expect(
			apiRequestTiming(
				entry(
					"https://music.example/api/v1/library/albums/3f2a9c1e-7b4d-4e8a-9c2f-1a2b3c4d5e6f?x=1",
				),
			),
		).toEqual({ route: "/api/v1/library/albums/{id}", duration: 120 });
		expect(
			apiRequestTiming(
				entry("http://127.0.0.1:43129/proxy/api/v1/playlists/20261209123456"),
			),
		).toEqual({ route: "/api/v1/playlists/{id}", duration: 120 });
		for (const name of [
			"https://music.example/api/v1/tracks/abc/stream",
			"https://music.example/api/v1/playback/queue/events",
			"https://music.example/api/v1/client-metrics",
			"https://music.example/assets/index.js",
		]) {
			expect(apiRequestTiming(entry(name))).toBeUndefined();
		}
		expect(
			apiRequestTiming(
				entry("https://music.example/api/v1/preferences", "img"),
			),
		).toBeUndefined();
	});

	it("times a page change to the frame after it resolved", async () => {
		vi.useFakeTimers();
		const { trackRouteChanges, startClientMetrics } =
			await import("./client-metrics");
		stubObservers([]);
		startClientMetrics();
		const listeners = new Map<
			string,
			(event: { pathChanged: boolean }) => void
		>();
		trackRouteChanges({
			state: {
				matches: [{ fullPath: "/" }, { fullPath: "/library/albums/$albumId" }],
			},
			subscribe(type, listener) {
				listeners.set(type, listener);
				return () => {};
			},
		});

		// A search change only, then a real page change taking 300 ms.
		listeners.get("onBeforeNavigate")?.({ pathChanged: false });
		listeners.get("onResolved")?.({ pathChanged: false });
		listeners.get("onBeforeNavigate")?.({ pathChanged: true });
		vi.advanceTimersByTime(300);
		listeners.get("onResolved")?.({ pathChanged: true });
		vi.advanceTimersByTime(20);
		window.dispatchEvent(new Event("pagehide"));

		const routes = reportedMetrics().filter(
			(metric) => metric.name === "client.route.change",
		);
		expect(routes).toHaveLength(1);
		expect(routes[0].value).toBeGreaterThanOrEqual(300);
		// Labelled with the page's template, never its concrete IDs.
		expect(routes[0]).toMatchObject({ route: "/library/albums/$albumId" });
		vi.useRealTimers();
		vi.unstubAllGlobals();
	});

	it("reports long animation frames and caps each name per report", async () => {
		const { recordClientMetric, startClientMetrics } =
			await import("./client-metrics");
		const frames = [80, 120].map((duration) => ({ duration }));
		stubObservers(["long-animation-frame"], { "long-animation-frame": frames });
		startClientMetrics();
		for (let index = 0; index < 20; index += 1) {
			recordClientMetric("client.image.load", index);
		}

		window.dispatchEvent(new Event("pagehide"));

		const metrics = reportedMetrics();
		expect(metrics).toContainEqual({ name: "client.frame.long", value: 120 });
		expect(
			metrics.filter((metric) => metric.name === "client.image.load"),
		).toHaveLength(8);
		vi.unstubAllGlobals();
	});
});

function reportedMetrics(): { name: string; value: number }[] {
	return reportClientMetrics.mock.calls.flatMap((call) => call[0].metrics);
}

/** A PerformanceObserver that hands `entries` of each supported type to observe(). */
function stubObservers(
	supported: string[],
	entries: Record<string, { duration: number }[]> = {},
) {
	vi.stubGlobal(
		"PerformanceObserver",
		class {
			static supportedEntryTypes = supported;
			constructor(
				private readonly callback: (list: {
					getEntries: () => { duration: number }[];
				}) => void,
			) {}
			observe({ type }: { type: string }) {
				this.callback({ getEntries: () => entries[type] ?? [] });
			}
		},
	);
}
