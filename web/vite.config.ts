import babel from "@rolldown/plugin-babel";
import tailwindcss from "@tailwindcss/vite";
import { devtools } from "@tanstack/devtools-vite";
import { tanstackRouter } from "@tanstack/router-plugin/vite";
import viteReact, { reactCompilerPreset } from "@vitejs/plugin-react";
import { readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { defineConfig, lazyPlugins, type Plugin } from "vite-plus";

const LAZY_HLS_CHUNK_SIZE_WARNING_LIMIT_KB = 550;
const DEFAULT_API_PROXY_TARGET = "http://localhost:8090";

const apiProxy = {
	target: process.env.VITE_PROXY_TARGET ?? DEFAULT_API_PROXY_TARGET,
	changeOrigin: true,
};

const proxyRoutes = {
	"/api": apiProxy,
	"/docs": apiProxy,
};

const DEBUG_ID_COMMENT = /\n\/\/# debugId=([0-9a-f-]{36})\s*$/;

/**
 * Registers each chunk's debug ID where the Sentry SDK reads it, so an error's
 * frames name the source map Sentry holds (ADR 0043). The line goes after the
 * code, which leaves every mapping in place.
 */
function sentryDebugIds(): Plugin {
	return {
		name: "earthly:sentry-debug-ids",
		apply: "build",
		async writeBundle(options, bundle) {
			for (const chunk of Object.values(bundle)) {
				if (chunk.type !== "chunk") continue;
				const file = join(options.dir ?? "dist", chunk.fileName);
				const code = await readFile(file, "utf8");
				const match = DEBUG_ID_COMMENT.exec(code);
				if (!match) continue;
				const register = `\n;{try{let g=globalThis;(g._sentryDebugIds=g._sentryDebugIds||{})[new Error().stack]="${match[1]}"}catch{}}`;
				await writeFile(
					file,
					code.slice(0, match.index) + register + code.slice(match.index),
				);
			}
		},
	};
}

const config = defineConfig({
	resolve: {
		tsconfigPaths: true,
		// React's profiling build runs <Profiler> callbacks in production too,
		// so slow commits reach client metrics.
		alias: [
			{ find: /^react-dom\/client$/, replacement: "react-dom/profiling" },
		],
	},
	build: {
		chunkSizeWarningLimit: LAZY_HLS_CHUNK_SIZE_WARNING_LIMIT_KB,
		outDir: "dist",
		emptyOutDir: true,
		// Maps stay out of the shipped files; CI uploads them to the Owner's
		// Sentry, which matches a minified frame by its debug ID (ADR 0043).
		sourcemap: "hidden",
		rolldownOptions: { output: { sourcemapDebugIds: true } },
	},
	server: {
		port: 3000,
		proxy: proxyRoutes,
	},
	preview: { proxy: proxyRoutes },
	plugins: lazyPlugins(() => [
		devtools(),
		tailwindcss(),
		tanstackRouter({ target: "react", autoCodeSplitting: true }),
		viteReact(),
		babel({ presets: [reactCompilerPreset()] }),
		sentryDebugIds(),
	]),
});

export default config;
