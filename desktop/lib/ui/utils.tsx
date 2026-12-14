// Derived from NSH examples/nsh-gallery-ui (Apache-2.0, © Longbridge); modified. See NOTICE.

import type { JSX, TextProps } from "nsh";
import { platform, split, Text } from "nsh";

export const pointer = platform.desktop;

export function partTestID(testID: string | undefined, part: string): string | undefined {
  return testID ? `${testID}-${part}` : undefined;
}

export type Live<T> = T | (() => T);

export const read = <T,>(v: Live<T> | undefined): T | undefined =>
  typeof v === "function" ? (v as () => T)() : v;

export type AsTextProps = Omit<TextProps, "children"> & {
  children?: string | number | JSX.Element;
};

function draw(
  kids: JSX.Element,
  text: AsTextProps,
  extra?: Partial<Omit<TextProps, "children" | "class" | "classList" | "style">>,
): JSX.Element {
  if (typeof kids === "string" || typeof kids === "number") {
    return (
      <Text {...extra} class={text.class} classList={text.classList} style={text.style}>
        {kids}
      </Text>
    );
  }
  if (Array.isArray(kids)) {
    return kids.map((kid) => draw(kid, text, extra));
  }
  if (typeof kids === "function") {
    const getter = kids as () => JSX.Element;
    return () => draw(getter(), text, extra);
  }
  return kids;
}

export function AsText(props: AsTextProps) {
  const [, extra] = split(props, ["children", "class", "classList", "style"]);
  return (
    <>
      {(() => {
        // Read children at the render site so style changes preserve child identity.
        return draw(props.children, props, extra);
      })()}
    </>
  );
}
