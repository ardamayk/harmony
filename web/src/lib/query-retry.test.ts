import { ApiError } from "@repo/api-client";
import { describe, expect, it } from "vite-plus/test";
import { isUnreachable, retryDelay, retryQuery } from "./query-retry";

const answered = (status: number) =>
	new ApiError(status, { error: "x", code: "x", message: "x" });

describe("query retry", () => {
	it("keeps trying while the Music Server does not answer", () => {
		const offline = new TypeError("Failed to fetch");
		expect(isUnreachable(offline)).toBe(true);
		expect(isUnreachable(answered(502))).toBe(true);
		expect(retryQuery(11, offline)).toBe(true);
		expect(retryQuery(12, offline)).toBe(false);
	});

	it("gives an answer three tries, like before", () => {
		for (const error of [
			answered(500),
			answered(404),
			new TypeError("Room event has an invalid payload"),
		]) {
			expect(isUnreachable(error)).toBe(false);
			expect(retryQuery(2, error)).toBe(true);
			expect(retryQuery(3, error)).toBe(false);
		}
	});

	it("waits at most four seconds between tries", () => {
		expect([0, 1, 2, 3, 9].map(retryDelay)).toEqual([
			1000, 2000, 4000, 4000, 4000,
		]);
	});
});
