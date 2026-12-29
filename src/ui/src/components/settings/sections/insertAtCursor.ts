/**
 * Put `text` where the cursor is, replacing any selection, and leave focus in
 * the textarea. `insertText` goes on the platform's undo stack; where it isn't
 * available the value is set directly and handed to `onValue`.
 */
export function insertAtCursor(
  field: HTMLTextAreaElement,
  text: string,
  onValue: (value: string) => void,
): void {
  const { selectionStart, selectionEnd } = field;
  field.focus();
  field.setSelectionRange(selectionStart, selectionEnd);
  if (document.execCommand?.("insertText", false, text)) return;
  field.setRangeText(text, selectionStart, selectionEnd);
  const end = selectionStart + text.length;
  field.setSelectionRange(end, end);
  onValue(field.value);
}
