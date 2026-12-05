import { formatCount } from "../../utils/format";

/** Format a token count for compact display in chat metadata. Thin alias of
 *  the shared `formatCount` so tokens read like every other count. */
export function formatTokens(n: number): string {
  return formatCount(n);
}
