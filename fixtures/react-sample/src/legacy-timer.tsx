import { Component } from "react";

export class LegacyTimer extends Component<{ seconds: number }> {
  componentDidUpdate() {
    console.log(this.props.seconds);
  }

  render() {
    return <span>{this.props.seconds}</span>;
  }
}
