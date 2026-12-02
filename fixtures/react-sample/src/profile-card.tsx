import { Badge } from "./badge.js";

export function ProfileCard(props: { name: string; score: number }) {
  const initials = props.name.slice(0, 2);
  const showScore = () => console.log(props.score);
  return (
    <article>
      <section onClick={showScore}><Badge label={initials} /><span>{props.score}</span></section>
    </article>
  );
}
