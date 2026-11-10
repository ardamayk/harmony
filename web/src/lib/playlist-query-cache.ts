import { playlistQueryKeys } from "@repo/ui/playback/playlist-query-keys";
import type { QueryClient } from "@tanstack/react-query";
import { libraryQueryKeys } from "#/lib/library-query-keys";

export { playlistQueryKeys };

export const PLAYLIST_PREVIEW_STALE_TIME_MS = 60_000;

export async function invalidatePlaylistCache(
	queryClient: QueryClient,
	playlistId?: string,
) {
	const invalidations = [
		queryClient.invalidateQueries({ queryKey: libraryQueryKeys.searches }),
		queryClient.invalidateQueries({ queryKey: playlistQueryKeys.list }),
	];
	if (playlistId) {
		invalidations.push(
			queryClient.invalidateQueries({
				queryKey: playlistQueryKeys.detail(playlistId),
			}),
			queryClient.invalidateQueries({
				queryKey: playlistQueryKeys.preview(playlistId),
			}),
		);
	} else {
		invalidations.push(
			queryClient.invalidateQueries({
				queryKey: ["playlist"],
			}),
		);
	}
	await Promise.all(invalidations);
}
