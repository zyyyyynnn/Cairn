import { Canvas } from "nsh";
import { colors } from "../lib/ui/theme";

export function ProgressRing(props: { size: number; fraction: number; stroke?: string }) {
  return <Canvas accessible={false} style={{ position: "absolute", top: 0, left: 0,
    width: props.size, height: props.size, pointerEvents: "none" }}
    draw={(cx, { width }) => {
      const center = width / 2;
      cx.lineWidth = 1.25;
      const radius = center - cx.lineWidth / 2;
      cx.strokeStyle = colors.border;
      cx.beginPath();
      cx.arc(center, center, radius, 0, 2 * Math.PI);
      cx.stroke();
      if (props.fraction <= 0) return;
      const start = -Math.PI / 2;
      cx.strokeStyle = props.stroke ?? colors.mutedForeground;
      cx.lineCap = "round";
      cx.beginPath();
      cx.arc(center, center, radius, start, start + 2 * Math.PI * props.fraction);
      cx.stroke();
    }} />;
}
