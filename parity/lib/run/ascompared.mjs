// What a scenario leaves out of the comparison, on both sides alike.
import { derived } from "./derived.mjs";
import { withoutNodeEnds } from "./nodeends.mjs";
import { withoutOpenings } from "./opening.mjs";
import { inTaliasNames, withoutAdded, withoutFeedback, withoutRaces, withoutRacingRefs, withoutRacingRequests } from "./racing.mjs";
import { withoutSecondEnds } from "./twice.mjs";
import { uncounted } from "./uncounted.mjs";

/** The records of a side as they are compared in `scenario`. */
export function asCompared(side, scenario) {
  const heard = withoutOpenings(side, scenario.toldAsOpened);
  const once = scenario.endedTwice ? withoutSecondEnds(heard, scenario.endedTwice) : heard;
  const ended = withoutNodeEnds(once, scenario.racingNodeEnds);
  const asked = withoutRacingRequests(inTaliasNames(withoutFeedback(ended)), scenario.racingRequests);
  const raced = withoutRacingRefs(withoutRaces(asked, scenario.racing), scenario.racingRefs);
  // The capabilities a scenario names are of what talia has not built yet.
  const settled = scenario.unbuilt ? withoutAdded(raced, scenario.unbuilt) : raced;
  const counted = scenario.uncounted ? uncounted(settled) : settled;
  return scenario.derived ? derived(counted) : counted;
}
