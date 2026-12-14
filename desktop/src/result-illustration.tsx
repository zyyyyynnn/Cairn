import { cleanup, computed, reduceMotion, signal, View, type MouseEvent, type ViewStyle } from "nsh";
import { Brand, type ResultArtwork } from "cairn-native";
import { Icon } from "nsh-icon";
import { isDark, motion } from "../lib/ui/theme";
import { fadeTiming } from "../lib/shell-motion";

const size = { width: 270, height: 216 };
const uri = (svg: string) => "data:image/svg+xml," + encodeURIComponent(svg);

function artwork(art: ResultArtwork) {
  return computed(() => {
    const source = Brand.resultArtwork(art, isDark());
    const [header, ...groups] = source.split(/\n(?=<g data-layer=)|<\/svg>/);
    const layer = (name: string, engaged = false) => {
      const group = groups.find(group => group.startsWith(`<g data-layer="${name}">`));
      if (!group) throw new Error(`Missing ${art} layer: ${name}`);
      return uri(header + (engaged ? `<g class="engaged">${group}</g>` : group) + "</svg>");
    };
    if (art === "catalog") return {
      base: layer("base"),
      drawer: { tray: layer("tray"), card: layer("card"), accent: layer("card", true),
        fascia: layer("fascia"), housing: layer("housing") },
    };
    return {
      base: layer("base"),
      parts: {
        moving: layer("moving"), front: layer("front"),
        carriage: art === "feeder" ? layer("carriage") : undefined,
        emblem: layer("emblem"), accent: layer("emblem", true),
      },
    };
  });
}

const images = { catalog: artwork("catalog"), terminal: artwork("terminal"), feeder: artwork("feeder") };

type Drawer = NonNullable<ReturnType<typeof images.catalog>["drawer"]>;
const drawerOutline = [[15, 98], [60, 72], [124, 97], [124, 124], [79, 157], [15, 132]];
const drawerHit = { left: 0, top: 70, width: 124, height: 96 };
const extension = 10;
const slope = 0.75;

function accent(engaged: boolean): ViewStyle {
  return { ...size, opacity: engaged ? 1 : 0, transitionProperty: "opacity",
    transitionDuration: fadeTiming().duration, transitionTimingFunction: "ease-out" };
}

function inDrawer(x: number, y: number) {
  return drawerOutline.every(([u, v], i) => {
    const [nextU, nextV] = drawerOutline[(i + 1) % drawerOutline.length];
    return (nextU - u) * (y - v) >= (nextV - v) * (x - u);
  });
}

function CatalogDrawer(props: { layers: Drawer; introduce: boolean }) {
  const state = signal<"entering" | "open" | "extended">(props.introduce && !reduceMotion() ? "entering" : "open");
  if (state() === "entering") {
    const frame = requestAnimationFrame(() => {
      if (state() === "entering") state.set("open");
    });
    cleanup(() => cancelAnimationFrame(frame));
  }
  const track = ({ position }: MouseEvent) => {
    const x = position.x, y = position.y + drawerHit.top;
    const over = inDrawer(x, y) || (state() === "extended" && !reduceMotion() && inDrawer(x + extension, y - extension * slope));
    state.set(over ? "extended" : "open");
  };
  const extended = () => state() === "extended";
  const travel = () => reduceMotion() ? 0 : extended() ? extension : state() === "entering" ? -7 : 0;
  return <>
    <View class="absolute inset-0" style={{ ...motion.transition("transform", "slow"),
      transitionDuration: 240, transitionDelay: extended() ? 0 : 35,
      transform: [{ translateX: -travel() }, { translateY: travel() * slope }] }}>
      <Icon icon={props.layers.tray} style={size} />
      <Icon icon={props.layers.card} class="absolute inset-0" style={{ ...size, ...motion.transition("transform", "fast"),
        transitionDelay: extended() ? 55 : 0, transform: [{ translateY: extended() && !reduceMotion() ? -5 : 0 }] }} />
      <If when={reduceMotion()}><Icon icon={props.layers.accent} class="absolute inset-0" style={accent(extended())} /></If>
      <Icon icon={props.layers.fascia} class="absolute inset-0" style={size} />
    </View>
    <Icon icon={props.layers.housing} class="absolute inset-0" style={size} />
    <View testID="catalog-drawer" class="absolute" focusable={false} style={drawerHit}
      onMouseEnter={track} onMouseMove={track} onMouseLeave={() => state.set("open")} />
  </>;
}

export function ResultIllustration(props: { art: ResultArtwork; engaged: boolean; introduce: boolean }) {
  const image = () => images[props.art]();
  const active = () => props.engaged && !reduceMotion();
  const paper = (): ViewStyle => ({
    ...motion.transition("transform", "slow"),
    transform: [{ translateY: active() ? -6 : 0 }],
  });
  const keycap = (): ViewStyle => ({
    ...motion.transition("transform", "fast"),
    transitionDuration: active() ? 100 : motion.fast.duration,
    transform: [{ translateY: active() ? 2.5 : 0 }],
  });
  const screen = (): ViewStyle => ({
    ...motion.transition("transform", "slow"),
    transformOrigin: "42.27% 45.3%",
    transform: [{ scale: active() ? 1.2 : 1 }],
  });
  return <View testID="empty-illustration" style={{ ...size, pointerEvents: image().drawer ? "box-none" : "none" }}>
    <Icon icon={image().base} style={size} />
    <If when={image().drawer}>{layers => <CatalogDrawer layers={layers()} introduce={props.introduce} />}</If>
    <If when={image().parts}>{parts => <>
      <Icon icon={parts().moving} class="absolute inset-0" style={[size, props.art === "terminal" ? keycap() : paper()]} />
      <Icon icon={parts().front} class="absolute inset-0" style={size} />
      <If when={parts().carriage}>{carriage =>
        <Icon icon={carriage()} class="absolute inset-0" style={{ ...size,
          ...motion.transition("transform", "slow"),
          transform: [{ translateX: active() ? 18 : 0 }, { translateY: active() ? 6 : 0 }] }} />}
      </If>
      <View class="absolute inset-0" style={props.art === "terminal" ? screen() : paper()}>
        <Icon icon={parts().emblem} style={size} />
        <Icon icon={parts().accent} class="absolute inset-0" style={accent(props.engaged)} />
      </View>
    </>}</If>
  </View>;
}
