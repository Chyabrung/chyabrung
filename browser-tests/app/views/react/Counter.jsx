import { useEffect, useState } from "react";
import "./counter.css";

export default function Counter({ total }) {
  const [clicks, setClicks] = useState(0);
  useEffect(() => {
    window.mounted = (window.mounted || 0) + 1;
    return () => {
      window.mounted--;
    };
  }, []);

  return (
    <button className="counter" onClick={() => setClicks(clicks + 1)}>
      {clicks} clicks of {total}
    </button>
  );
}
