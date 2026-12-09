import type { Album } from "@repo/api-client";

export function getAlbumArtistName(
	album: Pick<Album, "artistName" | "albumArtists">,
): string {
	return formatArtistCredits(album.albumArtists) ?? album.artistName;
}

export function getAlbumGenreNames(
	album: Pick<Album, "genres" | "genreItems">,
): string[] {
	if (album.genreItems !== undefined) {
		return album.genreItems.map((genre) => genre.name);
	}
	return album.genres ?? [];
}

function formatArtistCredits(
	credits?: Array<{ id: string; name: string }>,
): string | null {
	if (!credits || credits.length === 0) return null;
	return credits.map((credit) => credit.name).join(", ");
}
