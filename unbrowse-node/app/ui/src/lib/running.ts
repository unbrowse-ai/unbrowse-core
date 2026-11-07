/** The actions one screen has running, by label: each stays until its own answer, whatever else starts or ends. */
export function runningSet() {
  const labels = new Set<string>();
  return {
    /** Takes `label`, or says it is running already. */
    start(label: string): boolean {
      if (labels.has(label)) return false;
      labels.add(label);
      return true;
    },
    /** Lets `label` go, and answers the action to show as pending now, if any. */
    finish(label: string): string | null {
      labels.delete(label);
      return [...labels].at(-1) ?? null;
    },
  };
}
