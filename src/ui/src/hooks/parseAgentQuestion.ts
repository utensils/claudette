import type { AgentQuestionItem } from "../stores/useAppStore";
import type { QuestionOption } from "../utils/questionOption";

/**
 * Parse AskUserQuestion tool input JSON into question items.
 * Supports two formats:
 * - Single: { question: "...", options: [...] }
 * - Multi:  { questions: [{ header?, question, options, multiSelect? }] }
 *
 * Options can be strings or objects with label/description fields.
 */
export function parseAskUserQuestion(
  parsed: Record<string, unknown>
): AgentQuestionItem[] {
  // An ACP agent's permission, asked as a question: the host adds each
  // option's id and kind. Another agent's input could only imitate them.
  const permission = typeof parsed.acpMethod === "string";

  // Multi-question format
  if (Array.isArray(parsed.questions)) {
    return parsed.questions.map((q: Record<string, unknown>) => ({
      header: typeof q.header === "string" ? q.header : undefined,
      question: typeof q.question === "string" ? q.question : "",
      options: parseOptions(q.options, permission),
      multiSelect: q.multiSelect === true,
      ...(q.optional === true ? { optional: true } : {}),
    }));
  }

  // Single-question format
  if (typeof parsed.question === "string") {
    return [
      {
        question: parsed.question,
        options: parseOptions(parsed.options),
        multiSelect: false,
        ...(parsed.optional === true ? { optional: true } : {}),
      },
    ];
  }

  return [];
}

export function parseOptions(
  raw: unknown,
  permission = false,
): QuestionOption[] {
  if (!Array.isArray(raw)) return [];
  return raw.map((opt: unknown) => {
    if (typeof opt === "string") return { label: opt };
    if (typeof opt === "object" && opt !== null) {
      const o = opt as Record<string, unknown>;
      return {
        label: typeof o.label === "string" ? o.label : String(o.label ?? ""),
        description:
          typeof o.description === "string" ? o.description : undefined,
        ...(permission && typeof o.optionId === "string" ? { optionId: o.optionId } : {}),
        ...(permission && typeof o.kind === "string" ? { kind: o.kind } : {}),
      };
    }
    return { label: String(opt) };
  });
}
