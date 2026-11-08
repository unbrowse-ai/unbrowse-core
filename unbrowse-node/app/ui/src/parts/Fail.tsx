/** Why the last thing failed, in the failure colour; nothing while nothing has. */
export function Fail({ error }: { error: string | null | undefined }) {
  return error ? <p className="type-body text-fail-text">{error}</p> : null;
}
