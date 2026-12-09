import { isDesktopClient } from "#/desktop/bridge";
import { apiClient } from "#/lib/api";

type Metric = { name: string; value: number; route?: string };

const REPORT_INTERVAL_MS = 60_000;
/** The Music Server's limit for one report. */
const MAX_METRICS_PER_REPORT = 32;
/** Ignores the many interactions too short to feel slow. */
const EVENT_DURATION_THRESHOLD_MS = 40;
/** An album grid's covers must not crowd the other names out of a report. */
const MAX_PER_NAME_PER_REPORT = 8;
/** Album covers and Artist photos, also through the Desktop core's proxy. */
const IMAGE_PATH =
	/\/api\/v1\/library\/(albums\/[^/]+\/cover|artists\/[^/]+\/photo)$/;
/** A Music Server call, also through the Desktop core's proxy. */
const API_PATH = /^(?:\/proxy)?(\/api\/v1\/.+)$/;
/** Streams and long-lived event feeds have no duration worth timing; images have their own. */
const UNTIMED_API =
	/\/(stream|events|client-metrics|client-errors|cover|photo)$/;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

let pending: Metric[] = [];
let isRefused = false;
/** The page's route template, such as /library/albums/$albumId. */
let currentPage: string | undefined;
/** The first page, which the page-load metrics belong to. */
let landingPage: string | undefined;

export function recordClientMetric(
	name: string,
	value: number,
	route = currentPage,
) {
	if (isRefused) return;
	let sameName = 0;
	for (const metric of pending) if (metric.name === name) sameName += 1;
	if (sameName < MAX_PER_NAME_PER_REPORT) {
		pending.push(route ? { name, value, route } : { name, value });
	}
}

/** Time from now to the frame after the next one, such as a dialog appearing. */
export function recordUntilPainted(name: string) {
	const started = performance.now();
	requestAnimationFrame(() =>
		setTimeout(() => recordClientMetric(name, performance.now() - started)),
	);
}

/** A Music Server call's route and how long it took, as the client saw it. */
export function apiRequestTiming(entry: {
	name: string;
	initiatorType: string;
	startTime: number;
	responseEnd: number;
}): { route: string; duration: number } | undefined {
	if (
		entry.initiatorType !== "fetch" &&
		entry.initiatorType !== "xmlhttprequest"
	) {
		return undefined;
	}
	let path: string;
	try {
		path = new URL(entry.name).pathname;
	} catch {
		return undefined;
	}
	const api = API_PATH.exec(path)?.[1];
	if (!api || UNTIMED_API.test(api)) return undefined;
	const route = api
		.split("/")
		.map((segment) => (isId(segment) ? "{id}" : segment))
		.join("/");
	return { route, duration: entry.responseEnd - entry.startTime };
}

/** A UUID or a long run of digits; the Music Server drops labels with either. */
function isId(segment: string) {
	if (UUID.test(segment)) return true;
	return segment.length >= 8 && (segment.match(/\d/g)?.length ?? 0) >= 4;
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

type RouteEvent = { pathChanged: boolean };
type RouteEvents = {
	state: { matches: readonly { fullPath: string }[] };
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
		currentPage = router.state.matches.at(-1)?.fullPath;
		landingPage ??= currentPage;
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
			const api = apiRequestTiming(entry);
			if (api)
				recordClientMetric("client.api.request", api.duration, api.route);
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
				recordClientMetric(
					"client.page.ttfb",
					navigation.responseStart,
					landingPage,
				);
			}
			if (contentful > 0) {
				recordClientMetric("client.page.fcp", contentful, landingPage);
			}
			if (largestPaint > 0) {
				recordClientMetric("client.page.lcp", largestPaint, landingPage);
			}
			recordClientMetric("client.page.cls", layoutShift, landingPage);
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
