import { lazy, Suspense, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Factory } from "../../../types/factory";
import headerStyles from "../FactoryView.module.css";

// The editor pulls in the model registry and effort lists; load it when the drawer first opens.
const RecipeDrawer = lazy(() =>
  import("./RecipeDrawer").then((m) => ({ default: m.RecipeDrawer })),
);

/** The factory header's "Recipe" button and the drawer it opens. Open state is UI-only. */
export function RecipeDrawerButton({ factory }: { factory: Factory }) {
  const { t } = useTranslation("factoryRecipe");
  const [open, setOpen] = useState(false);
  return (
    <>
      <button
        type="button"
        className={headerStyles.btn}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        {t("drawer.open")}
      </button>
      {open && (
        <Suspense fallback={null}>
          <RecipeDrawer key={factory.id} factory={factory} onClose={() => setOpen(false)} />
        </Suspense>
      )}
    </>
  );
}
