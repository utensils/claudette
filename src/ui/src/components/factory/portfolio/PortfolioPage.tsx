import { PanelHeader } from "../../shared/PanelHeader";
import { RightSidebarToggle } from "../../shared/PanelToggles";
import { BoundedScrollPane } from "../../shared/BoundedScrollPane";
import { LazyFactoryView, lazyView } from "../lazyView";
import styles from "../../layout/Dashboard.module.css";
import viewStyles from "../../dashboard/DashboardView.module.css";

const PortfolioView = lazyView(() => import("./PortfolioView").then((m) => m.PortfolioView));

/** The page a project's factory group header opens: that project's
 *  factories, in the Dashboard's chrome. */
export function PortfolioPage({ repositoryId }: { repositoryId: string }) {
  return (
    <div className={styles.dashboard} data-factory-portfolio-page="">
      <PanelHeader left={null} right={<RightSidebarToggle />} />
      <BoundedScrollPane className={styles.scrollBody}>
        <div className={viewStyles.body}>
          <LazyFactoryView views={[PortfolioView]}>
            <PortfolioView repositoryId={repositoryId} />
          </LazyFactoryView>
        </div>
      </BoundedScrollPane>
    </div>
  );
}
