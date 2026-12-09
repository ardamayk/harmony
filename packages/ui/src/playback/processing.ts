export type ProcessingProfile = "direct" | "processed";
export type OutputMode = "system" | "direct-alsa" | "adaptive-system-rate";
export type OutputDevice = {
	id: string;
	name: string;
};
export type OutputDeviceIssue = {
	code: "busy-or-unsupported" | "disconnected";
	message: string;
};
export type ReplayGainMode = "off" | "track" | "album";
export type EffectiveReplayGainMode =
	| ReplayGainMode
	| "track-fallback"
	| "unavailable"
	| "unknown";
export type ReplayGainPreference = Exclude<ReplayGainMode, "off">;
export type EqualizerPreset =
	| "flat"
	| "bass-boost"
	| "vocal"
	| "treble-boost"
	| "custom";

export type EqualizerState = {
	isEnabled: boolean;
	preset: EqualizerPreset;
	gainsDb: number[];
};

export type ProcessingState = {
	profile: ProcessingProfile;
	softwareVolume: number;
	replayGainMode: ReplayGainMode;
	effectiveReplayGainMode: EffectiveReplayGainMode;
	replayGainPreference: ReplayGainPreference | null;
	equalizer: EqualizerState;
	effectiveAudioFilters: string[];
	transitionNotice: string | null;
};
