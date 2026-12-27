import { useEffect, useState } from "react";
import { OrbPage } from "./pages/OrbPage";
import { SettingsPage } from "./pages/SettingsPage";

function getRoute(): "orb" | "settings" {
  return window.location.hash.startsWith("#/orb") ? "orb" : "settings";
}

export function App() {
  const [route, setRoute] = useState<"orb" | "settings">(getRoute);

  useEffect(() => {
    const onHashChange = () => setRoute(getRoute());
    window.addEventListener("hashchange", onHashChange);
    return () => window.removeEventListener("hashchange", onHashChange);
  }, []);

  return route === "orb" ? <OrbPage /> : <SettingsPage />;
}

export default App;
