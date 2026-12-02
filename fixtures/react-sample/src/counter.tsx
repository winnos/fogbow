import { Component } from "react";

export class Counter extends Component<{ label: string }, { count: number }> {
  state = { count: 0 };
  increment = () => this.setState({ count: this.state.count + 1 });

  render() {
    return <button onClick={this.increment}>{this.props.label}: {this.state.count}</button>;
  }
}
