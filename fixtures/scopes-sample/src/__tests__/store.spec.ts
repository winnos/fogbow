import { createSession } from "../session/store";

export const startsSignedOut = createSession().signedIn === false;
