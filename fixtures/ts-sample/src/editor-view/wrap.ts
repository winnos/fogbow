export function compassProfile(label = "The compass bearings are recorded on a single long source line so the declaration continues across several display rows while keeping one logical number beside it. Each reading is calibrated against the same quiet reference point before the instrument moves again.") {
    return { label, bearing: 270, range: "The outer dial uses a continuous scale to record the readings from the north, south, east and west observations. The inner dial records the fraction of a turn needed to align the instrument with the small marker on the brass ring." };
}

export const compassCalibration = "Set the instrument on a level surface and rotate the outer ring slowly until the mark meets the fixed reference point. Write down the initial bearing and repeat the same measurement from the opposite side of the instrument before moving it.";

export const compassLedger = "The brass dial records a fresh reading at each stop. Keep the original reading beside the adjusted value so the observation can be repeated under the same conditions, even after the instrument has been returned to its storage case.";
