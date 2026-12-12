import { useEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import uPlot from "uplot";
import "uplot/dist/uPlot.min.css";
import { measure } from "./measure";

function App() {
  const container = useRef<HTMLDivElement>(null);
  const charts = useRef<uPlot[]>([]);
  const stop = useRef<(() => void) | null>(null);
  const [count, setCount] = useState(1);
  const [running, setRunning] = useState(false);
  const [status, setStatus] = useState("Ready · 60 s");

  useEffect(() => {
    charts.current = Array.from({ length: count }, (_, i) => new uPlot({
      width: 1500, height: 172,
      cursor: { show: false }, legend: { show: false },
      scales: { x: { time: false, range: [0, 10_000_000] }, y: { range: [-1.1, 1.1] } },
      axes: [{ values: (_, values) => values.map(x => (x / 1e6) + "s") }, {}],
      series: [{}, { stroke: ["#007568", "#365d9c", "#ac4c18", "#773c89"][i], spanGaps: false }],
    }, [[], []], container.current!));
    return () => charts.current.forEach(plot => plot.destroy());
  }, [count]);

  function toggle() {
    if (stop.current) { stop.current(); return; }
    setRunning(true);
    setStatus("0 / 60 s");
    stop.current = measure(charts.current, setStatus, message => {
      stop.current = null;
      setRunning(false);
      setStatus(message);
    });
  }

  return <>
    <header>
      <button onClick={toggle}>{running ? "Stop" : "Start"}</button>
      <button disabled={running} onClick={() => setCount(count === 1 ? 4 : 1)}>
        {count === 1 ? "1 plot" : "4 plots"}
      </button>
      <output>{status}</output>
    </header>
    <div ref={container} />
  </>;
}

createRoot(document.getElementById("root")!).render(<App />);
