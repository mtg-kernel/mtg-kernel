import { Button } from "@/components/ui/button";
import { opponent, verdict, type Frame } from "./pod";

export function Standings({ frame, next }: { frame: Frame; next: () => void }) {
  const last = frame.results.at(-1);
  const scoring = frame.event === "scoring";
  const done = frame.event === "complete";
  const rows = [...(frame.standings ?? [])].sort(
    (a, b) => b.points - a.points || a.chair - b.chair,
  );
  return (
    <section className="pod-center">
      <div className="pod-score">
        <h1>
          {done
            ? "Pod complete"
            : last
              ? verdict(last) + " vs Seat " + (opponent(last) + 1)
              : "Swiss standings"}
        </h1>
        <div className="pod-rounds">
          {frame.results.map((game) => (
            <div key={game.round}>
              <span>
                Round {game.round + 1} · Seat {opponent(game) + 1}
              </span>
              <b>
                {verdict(game)}
                {game.reason === "conceded" && " · Conceded"}
              </b>
            </div>
          ))}
        </div>
        {scoring ? (
          <p role="status">Finishing the other tables…</p>
        ) : (
          <table aria-label="Swiss standings">
            <thead>
              <tr>
                <th>Player</th>
                <th>Points</th>
              </tr>
            </thead>
            <tbody>
              {rows.map((row) => (
                <tr key={row.chair} data-you={row.chair === frame.human_chair}>
                  <th scope="row">
                    Seat {row.chair + 1}
                    {row.chair === frame.human_chair ? " · You" : ""}
                  </th>
                  <td>{row.points}</td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
        {!done && !scoring && frame.round && (
          <Button variant="primary" onClick={next}>
            Play round {frame.round.round + 1} · Seat {opponent(frame.round) + 1}
          </Button>
        )}
      </div>
    </section>
  );
}
