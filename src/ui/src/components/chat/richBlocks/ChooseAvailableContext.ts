import { createContext } from "react";

/**
 * Whether a choice block's Choose button has a composer to write to. True in
 * the chat transcript. Markdown surfaces with no composer on screen (the
 * Files tab and diff previews) provide false, and the buttons are hidden.
 */
export const ChooseAvailableContext = createContext(true);
