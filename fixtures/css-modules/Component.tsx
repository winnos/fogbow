import styles from "./button.module.css";
import card from "./card.module.scss";

export function Component() {
  return <section className={card.card}><button className={styles.fooBar}>Open</button></section>;
}
