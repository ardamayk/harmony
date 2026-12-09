import { isDesktopClient } from "#/desktop/bridge";
import { apiClient } from "#/lib/api";

type Metric = { name: string; value: number };

const REPORT_INTERVAL_MS = 60_000;
/** The Music Server's limit for one report. */
const MAX_METRICS_PER_REPORT = 32;
/** Ignores the many interactions too short to feel slow. */
const EVENT_DURATION_THRESHOLD_MS = 40;
/** An album grid's covers must not crowd the other names out of a report. */
const MAX_PER_NAME_PER_REPORT = 8;
/** One frame at 60 Hz: a shorter React commit cannot hold a frame up. */
const SLOW_COMMIT_MS = 16;
/** Album covers and Artist photos, also through the Desktop core's proxy. */
const IMAGE_PATH =
	/\/api\/v1\/library\/(albums\/[^/]+\/cover|artists\/[^/]+\/photo)$/;

let pending: Metric[] = [];
let isRefused = false;

export function recordClientMetric(name: string, value: number) {
	if (isRefused) return;
	let sameName = 0;
	for (const metric of pending) if (metric.name === name) sameName += 1;
	if (sameName < MAX_PER_NAME_PER_REPORT) pending.push({ name, value });
}

/** How long a cover or photo took to arrive; nothing for other resources. */
export function imageLoadDuration(entry: {
	name: string;
	initiatorType: string;
	startTime: number;
	responseEnd: number;
}): number | undefined {
	if (entry.initiatorType !== "img") return undefined;
	let path: string;
	try {
		path = new URL(entry.name).pathname;
	} catch {
		return undefined;
	}
	return IMAGE_PATH.test(path)
		? entry.responseEnd - entry.startTime
		: undefined;
}

/** A React `<Profiler>`'s onRender: only commits long enough to drop a frame. */
export function recordReactCommit(
	_id: string,
	_phase: string,
	actualDuration: number,
) {
	if (actualDuration >= SLOW_COMMIT_MS) {
		recordClientMetric("client.react.commit", actualDuration);
	}
}

type RouteEvent = { pathChanged: boolean };
type RouteEvents = {
	subscribe(
		type: "onBeforeNavigate" | "onResolved",
		listener: (event: RouteEvent) => void,
	): () => void;
};

/**
 * Time from leaving one page to the frame after the next one resolved, its
 * data and lazy code included. Search and hash changes are not page changes.
 */
export function trackRouteChanges(router: RouteEvents) {
	let started: number | undefined;
	router.subscribe("onBeforeNavigate", (event) => {
		if (event.pathChanged) started = performance.now();
	});
	router.subscribe("onResolved", (event) => {
		if (started === undefined || !event.pathChanged) return;
		const from = started;
		started = undefined;
		// The task after the next frame runs once that frame is painted.
		requestAnimationFrame(() =>
			setTimeout(() =>
				recordClientMetric("client.route.change", performance.now() - from),
			),
		);
	});
}

function reportPending() {
	const metrics = pending.slice(0, MAX_METRICS_PER_REPORT);
	pending = pending.slice(MAX_METRICS_PER_REPORT);
	if (metrics.length === 0) return;
	apiClient
		.reportClientMetrics({
			client: isDesktopClient() ? "desktop" : "web",
			metrics,
		})
		.catch(() => {
			// A Guest, or an older Music Server: measuring is not worth retrying.
			isRefused = true;
			pending = [];
		});
}

function observe(
	type: string,
	onEntries: (entries: PerformanceEntry[]) => void,
	options: PerformanceObserverInit = {},
) {
	if (!PerformanceObserver.supportedEntryTypes?.includes(type)) return;
	new PerformanceObserver((list) => onEntries(list.getEntries())).observe({
		type,
		buffered: true,
		...options,
	});
}

/** The largest value of each page metric so far, reported once. */
export function largestEventDuration(
	entries: readonly { duration: number }[],
	largest: number,
): number {
	return entries.reduce(
		(most, entry) => Math.max(most, entry.duration),
		largest,
	);
}

/** Measures the page in the browser's own terms, with no third party. */
export function startClientMetrics() {
	if (typeof PerformanceObserver === "undefined") return;
	let contentful = 0;
	let largestPaint = 0;
	let layoutShift = 0;
	let interaction = 0;

	observe("paint", (entries) => {
		for (const entry of entries) {
			if (entry.name === "first-contentful-paint") contentful = entry.startTime;
		}
	});
	observe("largest-contentful-paint", (entries) => {
		largestPaint = entries.at(-1)?.startTime ?? largestPaint;
	});
	observe("layout-shift", (entries) => {
		for (const entry of entries as (PerformanceEntry & {
			hadRecentInput: boolean;
			value: number;
		})[]) {
			if (!entry.hadRecentInput) layoutShift += entry.value;
		}
	});
	// Long animation frames (Chromium) are what a stutter looks like.
	observe("long-animation-frame", (entries) => {
		for (const entry of entries) {
			recordClientMetric("client.frame.long", entry.duration);
		}
	});
	observe("resource", (entries) => {
		for (const entry of entries as PerformanceResourceTiming[]) {
			const duration = imageLoadDuration(entry);
			if (duration !== undefined) {
				recordClientMetric("client.image.load", duration);
			}
		}
	});
	observe(
		"event",
		(entries) => {
			interaction = largestEventDuration(entries, interaction);
		},
		{
			durationThreshold: EVENT_DURATION_THRESHOLD_MS,
		} as PerformanceObserverInit,
	);

	let hasReportedPage = false;
	const reportPage = () => {
		if (!hasReportedPage) {
			hasReportedPage = true;
			const navigation = performance.getEntriesByType("navigation")[0] as
				| PerformanceNavigationTiming
				| undefined;
			if (navigation) {
				recordClientMetric("client.page.ttfb", navigation.responseStart);
			}
			if (contentful > 0) recordClientMetric("client.page.fcp", contentful);
			if (largestPaint > 0) recordClientMetric("client.page.lcp", largestPaint);
			recordClientMetric("client.page.cls", layoutShift);
		}
		if (interaction > 0) {
			recordClientMetric("client.interaction.inp", interaction);
			interaction = 0;
		}
		reportPending();
	};
	document.addEventListener("visibilitychange", () => {
		if (document.visibilityState === "hidden") reportPage();
	});
	window.addEventListener("pagehide", reportPage);
	setInterval(reportPage, REPORT_INTERVAL_MS);
}
