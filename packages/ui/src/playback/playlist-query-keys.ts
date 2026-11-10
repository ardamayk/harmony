/** React Query keys for Playlists, shared by the Player Bar and the Web Client. */
export const playlistQueryKeys = {
	list: ["playlists"] as const,
	detail: (playlistId: string) => ["playlist", playlistId] as const,
	favoritesFallback: ["playlist", "favorites"] as const,
	preview: (playlistId: string) => ["playlist", playlistId, "preview"] as const,
};
