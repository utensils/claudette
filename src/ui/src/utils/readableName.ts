/** `request_changes` reads as "Request changes". Only the first letter changes
 *  case. */
export function readableName(id: string): string {
  const words = id.split(/[-_]/).filter(Boolean).join(" ");
  return words.charAt(0).toUpperCase() + words.slice(1);
}
