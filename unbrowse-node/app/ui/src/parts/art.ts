// Uni and the U mark, painted with the film's own brush code (seedance-studio/projects/unbrowse-mg) and keyed off
// its paper, so the watercolour, the ink and the soft shadow sit on the app's paper the way they sit in the film.
import mark from "../art/mark.png";
import neutral from "../art/uni-neutral.png";
import happy from "../art/uni-happy.png";
import sleepy from "../art/uni-sleepy.png";
import nervous from "../art/uni-nervous.png";
import surprised from "../art/uni-surprised.png";
import idea from "../art/uni-idea.png";
import thinking from "../art/uni-thinking.png";
import proud from "../art/uni-proud.png";
import determined from "../art/uni-determined.png";
import cityMap from "../art/city-map.jpg";

export const uni = { neutral, happy, sleepy, nervous, surprised, idea, thinking, proud, determined } as const;
export type Mood = keyof typeof uni;
export { mark, cityMap };
