import {Show, For} from "solid-js/web";

// generated from the Rust key table: `./scripts/gen-key-table.sh` (see docs/README.md)
import keyTable from "@root/data/keys.json";

type KeyEntry = {evdev: string; code: number; name: string; aliases: string[]};

const keys = (keyTable as KeyEntry[]).map(entry => ({
  ...entry,
  // descriptions are keyed by the evdev name without the KEY_ prefix, e.g. "leftctrl"
  id: entry.evdev.toLowerCase().replace(/^key_/, ""),
}));

const descriptions: Record<string, string> = {
  brl_dot1: "braille dot 1",
  brl_dot2: "braille dot 2",
  brl_dot3: "braille dot 3",
  brl_dot4: "braille dot 4",
  brl_dot5: "braille dot 5",
  brl_dot6: "braille dot 6",
  brl_dot7: "braille dot 7",
  brl_dot8: "braille dot 8",
  brl_dot9: "braille dot 9",
  brl_dot10: "braille dot 10",
  btn_left: "left mouse button",
  btn_right: "right mouse button",
  btn_middle: "middle mouse button",
  down: "'down' directional key",
  f1: "function 1",
  f2: "function 2",
  f3: "function 3",
  f4: "function 4",
  f5: "function 5",
  f6: "function 6",
  f7: "function 7",
  f8: "function 8",
  f9: "function 9",
  f10: "function 10",
  f11: "function 11",
  f12: "function 12",
  f13: "function 13",
  f14: "function 14",
  f15: "function 15",
  f16: "function 16",
  f17: "function 17",
  f18: "function 18",
  f19: "function 19",
  f20: "function 20",
  f21: "function 21",
  f22: "function 22",
  f23: "function 23",
  f24: "function 24",
  kp0: "keypad 0",
  kp1: "keypad 1",
  kp2: "keypad 2",
  kp3: "keypad 3",
  kp4: "keypad 4",
  kp5: "keypad 5",
  kp6: "keypad 6",
  kp7: "keypad 7",
  kp8: "keypad 8",
  kp9: "keypad 9",
  kpasterisk: "keypad '*'",
  kpcomma: "keypad ','",
  kpdot: "keypad '.'",
  kpenter: "keypad 'center'",
  kpequal: "keypad '='",
  kpjpcomma: "keypad Japanese '、'",
  kpleftparen: "keypad '('",
  kpminus: "keypad '-'",
  kpplus: "keypad '+'",
  kpplusminus: "keypad '+/-'",
  kprightparen: "keypad ')'",
  kpslash: "keypad '/'",
  left: "'left' directional key",
  leftalt: "left meta",
  leftctrl: "left control",
  leftmeta: "left meta",
  leftshift: "left shift",
  numeric_0: "numpad 0",
  numeric_1: "numpad 1",
  numeric_2: "numpad 2",
  numeric_3: "numpad 3",
  numeric_4: "numpad 4",
  numeric_5: "numpad 5",
  numeric_6: "numpad 6",
  numeric_7: "numpad 7",
  numeric_8: "numpad 8",
  numeric_9: "numpad 9",
  numeric_a: "numpad 'a'",
  numeric_b: "numpad 'b'",
  numeric_c: "numpad 'c'",
  numeric_d: "numpad 'd'",
  numeric_pound: "numpad '£'",
  numeric_star: "numpad '*'",
  right: "'right' directional key",
  rightalt: "right alt",
  rightctrl: "right control",
  rightmeta: "right meta",
  rightshift: "right shift",
  up: "'up' directional key",
  yen: "JPY (円)",
};



const ValidKeysTable = () => {
  return (
    <>
      <table>
      <tbody>
        <tr>
          <th>Key name</th>
          <th>Also accepted</th>
          <th>Description</th>
        </tr>
        <For each={keys}>
          {(key) =>
            <tr>
              <td><code>{key.name}</code></td>
              <td>
                <Show when={key.aliases.length > 0}>
                  {key.aliases.join(", ")}
                </Show>
              </td>
              <td>{descriptions[key.id]}</td>
            </tr>
          }
        </For>
      </tbody>
      </table>
    </>
  );
}

export default ValidKeysTable;
