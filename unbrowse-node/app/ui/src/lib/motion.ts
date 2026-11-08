/** The owner asked their system for less motion: what moves on its own holds still, or jumps to where it ends. */
export const reducedMotion = () => window.matchMedia("(prefers-reduced-motion: reduce)").matches;
