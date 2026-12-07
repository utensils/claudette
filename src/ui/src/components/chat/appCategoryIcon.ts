import type { AppCategory } from "../../types/apps";
import type { IconName } from "../ui";

/** The fallback glyph for a detected external app, by what it opens:
 *  editors get `code`, file managers (Finder, Explorer) `folder-open`,
 *  terminals `terminal`, IDEs `system`. */
export function appCategoryIconName(category: AppCategory): IconName {
  switch (category) {
    case "editor":
      return "code";
    case "file_manager":
      return "folder-open";
    case "terminal":
      return "terminal";
    case "ide":
      return "system";
  }
}
