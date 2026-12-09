import { ApiError } from "@repo/api-client";

/** Long enough for Wi-Fi to join after a login that started Harmony first. */
const UNREACHABLE_RETRIES = 12;
const ANSWERED_RETRIES = 3;
const MAX_RETRY_DELAY_MS = 4_000;

/**
 * The Music Server gave no answer: the network is still coming up, or the
 * Desktop core says the same with 502–504. Anything it answered is final.
 */
export function isUnreachable(error: unknown): boolean {
	if (error instanceof ApiError)
		return error.status >= 502 && error.status <= 504;
	return error instanceof TypeError && /fetch|network/i.test(error.message);
}

/** Keeps trying a Music Server that is not there yet, at most 4 s apart. */
export function retryQuery(failureCount: number, error: unknown): boolean {
	return (
		failureCount <
		(isUnreachable(error) ? UNREACHABLE_RETRIES : ANSWERED_RETRIES)
	);
}

export function retryDelay(attempt: number): number {
	return Math.min(1000 * 2 ** attempt, MAX_RETRY_DELAY_MS);
}
