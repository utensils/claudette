export { formatCost } from "../../../utils/format";

export function estimateCost(totalTokens: number): number {
  return (totalTokens / 1_000_000) * 15;
}
