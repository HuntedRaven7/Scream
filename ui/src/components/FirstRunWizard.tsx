import { useState } from "react";
import type { SquawkApi } from "../api";

interface Explainer {
  title: string;
  description: string;
  settings_hint: string;
}

const EXPLAINERS: Explainer[] = [
  {
    title: "Microphone access",
    description:
      "Squawk needs your microphone to transcribe speech. Audio never leaves this computer.",
    settings_hint: "Linux: check your compositor's audio permission settings.",
  },
  {
    title: "Global shortcut",
    description:
      "Lets Squawk receive your dictation hotkey while another app is focused. On Wayland, bind `squawk --toggle` in your compositor.",
    settings_hint: "See docs/PLATFORMS.md for GNOME, KDE, Sway and Hyprland.",
  },
];

interface Props {
  api: SquawkApi;
  onDone: () => void;
}

export function FirstRunWizard({ api, onDone }: Props) {
  const [step, setStep] = useState(0);
  const [status, setStatus] = useState<string | null>(null);

  async function runSelfTest() {
    setStatus("Running 10-second local model self-test…");
    try {
      const result = await api.processText("hello world twenty three", false);
      setStatus(`Self-test transcript: ${result}`);
    } catch (e) {
      setStatus(e instanceof Error ? e.message : String(e));
    }
  }

  return (
    <section aria-labelledby="wizard-heading">
      <h2 id="wizard-heading">Welcome to Squawk</h2>
      <p className="privacy-note">
        Nothing leaves this computer. No account, no cloud, no telemetry.
      </p>
      {EXPLAINERS[step] && (
        <div>
          <h3>{EXPLAINERS[step].title}</h3>
          <p>{EXPLAINERS[step].description}</p>
          <p className="hint">{EXPLAINERS[step].settings_hint}</p>
        </div>
      )}
      {step === EXPLAINERS.length && (
        <div>
          <h3>Local self-test</h3>
          <p>
            We recommend Whisper Tiny on CPU. Run a quick local test to confirm
            your setup.
          </p>
          <button type="button" onClick={() => void runSelfTest()}>
            Run self-test
          </button>
          {status && <output>{status}</output>}
        </div>
      )}
      <div className="wizard-actions">
        {step > 0 && (
          <button type="button" onClick={() => setStep((s) => s - 1)}>
            Back
          </button>
        )}
        {step < EXPLAINERS.length ? (
          <button type="button" onClick={() => setStep((s) => s + 1)}>
            Next
          </button>
        ) : (
          <button type="button" onClick={onDone}>
            Finish setup
          </button>
        )}
      </div>
    </section>
  );
}
