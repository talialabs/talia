import { decode, pick } from "../harness.mjs";
import { model } from "../modules.mjs";
import { modelSelection } from "../scenarios.mjs";

// The form old rows hold, which upstream's decoder turns into a list.
const legacy = () =>
  pick([
    { effort: "high" },
    { effort: "high", fastMode: true },
    { fastMode: true, effort: "high" },
    { " effort ": "  high  ", blank: "  ", "": "x", other: 3 },
    {},
  ]);
const any = () => {
  const selection = modelSelection();
  return pick([0, 1, 2]) === 0 ? { ...selection, options: legacy() } : selection;
};

export default (g) => {
  for (let index = 0; index < 200; index++) {
    const left = any();
    const right = pick([0, 1]) === 0 ? { ...any(), instanceId: left.instanceId, model: left.model } : any();
    g.add(
      "model_selections_equal",
      null,
      { left, right },
      model.modelSelectionsEqual(decode("ModelSelection", left), decode("ModelSelection", right)),
    );
  }
};
