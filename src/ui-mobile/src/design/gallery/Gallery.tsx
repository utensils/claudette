import type { ReactNode } from "react";
import { useState } from "react";
import { useTranslation } from "react-i18next";
import {
  BottomSheet,
  Card,
  Chip,
  Composer,
  GroupedList,
  Icon,
  IconButton,
  ListRow,
  Meter,
  ModelChip,
  NavBar,
  PillButton,
  PillRow,
  SectionHeader,
  SegmentedControl,
  SendButton,
  StatusGlyph,
  Switch,
  TabBar,
  TextInputRow,
  type StatusGlyphState,
} from "../index";
import { ICON_PATHS, type IconName } from "../icons";
import styles from "./Gallery.module.css";

const STATES: readonly StatusGlyphState[] = [
  "running",
  "needs-you",
  "plan",
  "done",
  "stopped",
  "idle",
  "sleeping",
];

const ICON_NAMES = Object.keys(ICON_PATHS) as IconName[];

/** One block of the gallery: a heading and whatever it demonstrates. */
function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className={styles.section}>
      <h2 className={styles.heading}>{title}</h2>
      <div className={styles.body}>{children}</div>
    </section>
  );
}

/**
 * Every primitive in every state, for review screenshots and as the living
 * spec screen workers copy from. Reached only through `gallery.html` in dev.
 */
export function Gallery() {
  const { t } = useTranslation("gallery");
  const [switchOn, setSwitchOn] = useState(true);
  const [switchOff, setSwitchOff] = useState(false);
  const [segment, setSegment] = useState<"active" | "recent" | "archived">("active");
  const [tab, setTab] = useState<"inbox" | "workspaces" | "factories" | "usage">("inbox");
  const [text, setText] = useState("");
  const [sheetOpen, setSheetOpen] = useState(false);
  const noop = () => undefined;

  return (
    <main className={styles.page}>
      <h1 className={styles.title}>{t("title")}</h1>
      <p className={styles.intro}>{t("intro")}</p>

      <Section title={t("section_glyphs")}>
        <div className={styles.glyphGrid}>
          {STATES.map((state) => (
            <div key={state} className={styles.glyphCell}>
              <StatusGlyph state={state} size="sm" />
              <StatusGlyph state={state} size="lg" />
              <StatusGlyph state={state} size="lg" decorative />
            </div>
          ))}
        </div>
        <p className={styles.note}>
          {t("size_sm")} / {t("size_lg")}
        </p>
      </Section>

      <Section title={t("section_models")}>
        <div className={styles.wrap}>
          <ModelChip model="claude-opus-5-5" source="input" effort="high" />
          <ModelChip model="claude-sonnet-5-5" source="parent" />
          <ModelChip model="claude-haiku-5-5" source="definition" />
          <ModelChip model="claude-fable-5-2" />
          <ModelChip model="gpt-6.2-sol" source="provider" />
        </div>
        <p className={styles.note}>
          {t("model_chosen")} / {t("model_inherited")}
        </p>
      </Section>

      <Section title={t("section_pills")}>
        <PillRow>
          <PillButton label={t("pill_ghost")} variant="ghost" onPress={noop} />
          <PillButton label={t("pill_default")} onPress={noop} />
          <PillButton label={t("pill_primary")} variant="primary" onPress={noop} />
        </PillRow>
        <PillRow>
          <PillButton label={t("pill_icon")} icon="pull-request" variant="primary" onPress={noop} />
          <PillButton label={t("pill_disabled")} disabled onPress={noop} />
        </PillRow>
        <PillRow>
          <PillButton label={t("pill_long")} variant="primary" onPress={noop} />
        </PillRow>
      </Section>

      <Section title={t("section_icon_buttons")}>
        <div className={styles.wrap}>
          <IconButton icon="search" label={t("ib_search")} onPress={noop} />
          <IconButton icon="chat-new" label={t("ib_new")} onPress={noop} />
          <IconButton icon="chevron-left" variant="plain" label={t("ib_back")} onPress={noop} />
          <SendButton mode="send" label={t("send_send")} onPress={noop} />
          <SendButton mode="stop" label={t("send_stop")} onPress={noop} />
        </div>
      </Section>

      <Section title={t("section_switch")}>
        <div className={styles.wrap}>
          <Switch checked={switchOn} onChange={setSwitchOn} label={t("switch_on")} />
          <Switch checked={switchOff} onChange={setSwitchOff} label={t("switch_off")} />
          <Switch checked={false} disabled onChange={noop} label={t("switch_row")} />
        </div>
      </Section>

      <Section title={t("section_segmented")}>
        <SegmentedControl
          label={t("segmented_label")}
          value={segment}
          onChange={setSegment}
          options={[
            { value: "active", label: t("segment_active") },
            { value: "recent", label: t("segment_recent") },
            { value: "archived", label: t("segment_archived") },
          ]}
        />
      </Section>

      <Section title={t("section_chips")}>
        <div className={styles.wrap}>
          <Chip>{t("chip_neutral")}</Chip>
          <Chip variant="ok" icon="check">
            {t("chip_ok")}
          </Chip>
          <Chip variant="warn" icon="ci-running">
            {t("chip_warn")}
          </Chip>
          <Chip variant="bad" icon="warning">
            {t("chip_bad")}
          </Chip>
          <Chip variant="ask">{t("chip_ask")}</Chip>
        </div>
      </Section>

      <Section title={t("section_meter")}>
        <Meter value={62} label={t("meter_claude")} valueText={t("meter_claude_value")} />
        <Meter value={48} label={t("meter_budget")} valueText={t("meter_budget_value")} />
      </Section>

      <Section title={t("section_cards")}>
        <Card>
          <div className={styles.cardHead}>
            <StatusGlyph state="plan" />
            <div>
              <div className={styles.cardTitle}>{t("card_plain_title")}</div>
              <div className={styles.cardSub}>{t("card_plain_body")}</div>
            </div>
          </div>
        </Card>
        <Card variant="ask">
          <div className={styles.cardHead}>
            <StatusGlyph state="needs-you" />
            <div>
              <div className={styles.cardTitle}>{t("card_ask_title")}</div>
              <div className={styles.cardSub}>{t("card_ask_sub")}</div>
            </div>
          </div>
          <p className={styles.cardQuestion}>{t("card_ask_question")}</p>
          <PillRow>
            <PillButton label={t("card_answer")} onPress={noop} />
          </PillRow>
        </Card>
      </Section>

      <Section title={t("section_headers")}>
        <SectionHeader title={t("header_title")} trailing={t("header_trailing")} />
      </Section>

      <Section title={t("section_lists")}>
        <GroupedList label={t("list_label")}>
          <ListRow
            leading={<StatusGlyph state="running" />}
            title={t("row_one_title")}
            subtitle={t("row_one_sub")}
            meta="11m"
          />
          <ListRow
            leading={<StatusGlyph state="running" />}
            title={t("row_two_title")}
            subtitle={t("row_two_sub")}
            meta="7m"
          />
          <ListRow
            leading={<StatusGlyph state="plan" />}
            title={t("row_three_title")}
            subtitle={t("row_three_sub")}
            meta="5m"
          />
          <ListRow
            leading={<StatusGlyph state="needs-you" />}
            title={t("row_pressable")}
            subtitle={t("row_pressable_sub")}
            trailing={<Icon name="chevron-right" />}
            onPress={noop}
          />
        </GroupedList>
      </Section>

      <Section title={t("section_nav")}>
        <div className={styles.frame}>
          <NavBar
            title={t("nav_large_title")}
            trailing={<IconButton icon="chat-new" label={t("nav_new")} onPress={noop} />}
          />
        </div>
        <div className={styles.frame}>
          <NavBar
            variant="compact"
            title={t("nav_compact_title")}
            subtitle={t("nav_compact_sub")}
            onBack={noop}
            trailing={<IconButton icon="more" label={t("ib_new")} onPress={noop} />}
          />
        </div>
      </Section>

      <Section title={t("section_tabs")}>
        <div className={styles.frame}>
          <TabBar
            label={t("tabs_label")}
            value={tab}
            onChange={setTab}
            items={[
              { id: "inbox", label: t("tab_inbox"), icon: "notify", badge: 3 },
              { id: "workspaces", label: t("tab_workspaces"), icon: "folder" },
              { id: "factories", label: t("tab_factories"), icon: "workflow" },
              { id: "usage", label: t("tab_usage"), icon: "usage" },
            ]}
          />
        </div>
      </Section>

      <Section title={t("section_input")}>
        <div className={styles.frame}>
          <Composer>
            <div className={styles.wrap}>
              <ModelChip model="claude-opus-5-5" effort="high" />
              <Chip>{t("chip_neutral")}</Chip>
            </div>
            <TextInputRow
              label={t("input_label")}
              placeholder={t("input_placeholder")}
              value={text}
              onChange={setText}
              trailing={
                <>
                  <IconButton icon="voice" variant="plain" label={t("input_voice")} onPress={noop} />
                  <SendButton mode="send" label={t("send_send")} onPress={noop} />
                </>
              }
            />
          </Composer>
        </div>
      </Section>

      <Section title={t("section_sheet")}>
        <PillButton label={t("sheet_open")} onPress={() => setSheetOpen(true)} />
        <BottomSheet open={sheetOpen} onClose={() => setSheetOpen(false)} label={t("sheet_label")}>
          <div className={styles.cardHead}>
            <StatusGlyph state="needs-you" />
          </div>
          <p className={styles.sheetQuestion}>{t("sheet_question")}</p>
          <PillRow>
            <PillButton label={t("sheet_cancel")} variant="ghost" onPress={() => setSheetOpen(false)} />
            <PillButton label={t("sheet_next")} variant="primary" onPress={() => setSheetOpen(false)} />
          </PillRow>
        </BottomSheet>
      </Section>

      <Section title={t("section_icons")}>
        <div className={styles.iconGrid}>
          {ICON_NAMES.map((name) => (
            <span key={name} className={styles.iconCell}>
              <Icon name={name} size={22} />
              <span className={styles.iconName}>{name}</span>
            </span>
          ))}
        </div>
      </Section>
    </main>
  );
}
