import { readdirSync, readFileSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vite-plus/test";

// BUG-002 (docs/bug-log.md): a @repo/ui mock built from scratch drops every
// export it does not list, so moving a helper into @repo/ui breaks the tests.
// Mocks must start from the real module and override only what they fake.
const webSource = import.meta.dirname;
const repoRoot = join(webSource, "../..");

function testFiles(directory: string): string[] {
	return readdirSync(directory, { withFileTypes: true }).flatMap((entry) => {
		const path = join(directory, entry.name);
		if (entry.isDirectory()) return testFiles(path);
		return /\.test\.tsx?$/.test(entry.name) ? [path] : [];
	});
}

const REPO_UI_MOCK =
	/vi\.mock\(\s*["']@repo\/ui["']\s*,\s*(?:async\s*)?\(([^)]*)\)\s*=>/g;

export function scratchRepoUiMocks(source: string): number {
	let count = 0;
	for (const match of source.matchAll(REPO_UI_MOCK)) {
		if (match[1].trim() !== "importOriginal") count++;
	}
	return count;
}

describe("@repo/ui test mocks", () => {
	it("flags a factory without importOriginal and ignores other modules", () => {
		expect(
			scratchRepoUiMocks('vi.mock("@repo/ui", () => ({ toast: {} }));'),
		).toBe(1);
		expect(
			scratchRepoUiMocks(
				'vi.mock("@repo/ui", async (importOriginal) => ({ ...(await importOriginal()) }));',
			),
		).toBe(0);
		expect(scratchRepoUiMocks('vi.mock("@repo/api-client", () => ({}));')).toBe(
			0,
		);
		expect(
			scratchRepoUiMocks('vi.mock("@repo/ui/guest-access", () => ({}));'),
		).toBe(0);
	});

	it("start from the real module in every web test", () => {
		const offenders = testFiles(webSource)
			.filter((path) => path !== import.meta.filename)
			.filter((path) => scratchRepoUiMocks(readFileSync(path, "utf8")) > 0)
			.map((path) => relative(repoRoot, path));
		expect(offenders).toEqual([]);
	});
});
