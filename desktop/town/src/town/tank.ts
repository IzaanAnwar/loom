// The water tower shows loom's free disk space.

/** The water tower's level as drawn: whole sixteenths of its height, so a disk figure that moves a little draws nothing. */
export const tankLevel = (freeGb: number) => Math.round(Math.max(0.04, Math.min(1, freeGb / 30)) * 16) / 16;
