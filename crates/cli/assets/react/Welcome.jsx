import { useEffect, useRef } from "react";
import { drawing, scene, startDrum } from "./welcome/drum.js";
import "./welcome/welcome.css";

const docs = "https://github.com/Chyabrung/chyabrung/blob/main/docs";

export default function Welcome({ app, version, env }) {
  return (
    <div className="welcome">
      <main>
        <section className="text">
          <h1>{app} is running</h1>
          <p>Chyabrung brings routing, database, login and views together in one framework. We suggest starting with the following.</p>
          <ul>
            <li>Read the <a href={`${docs}/README.md`} target="_blank" rel="noopener">Documentation</a></li>
            <li>Explore the <a href={`${docs}/features.md`} target="_blank" rel="noopener">Feature list</a></li>
            <li>Edit <code>views/react/Welcome.jsx</code> to change this page</li>
          </ul>
          <a className="start" href={`${docs}/getting-started.md`} target="_blank" rel="noopener">Get started</a>
          <p className="meta">Chyabrung v{version} · {env}</p>
        </section>
        <Drum />
      </main>
    </div>
  );
}

function Drum() {
  const drum = useRef(null);
  const wave = useRef(null);
  useEffect(() => startDrum(drum.current, wave.current, scene), []);

  return (
    <section className="stage" aria-label="Chyabrung drum">
      <div className="wave" ref={wave} />
      <button className="drum" type="button" aria-label="Play the drum" ref={drum}>
        <span dangerouslySetInnerHTML={{ __html: drawing }} />
        <canvas aria-hidden="true" />
      </button>
    </section>
  );
}
