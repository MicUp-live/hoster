import { Component } from 'preact'

export class BoothErrorBoundary extends Component {
  constructor(props) {
    super(props)
    this.state = { error: null }
  }

  static getDerivedStateFromError(error) {
    return { error }
  }

  render() {
    if (this.state.error) {
      return (
        <main class="booth-shell" role="alert">
          <div class="conflict-banner">
            <p class="conflict-text">
              Booth Console encountered a render error: {String(this.state.error?.message || this.state.error)}
            </p>
            <button
              type="button"
              class="btn btn--primary btn--sm"
              onClick={() => this.setState({ error: null })}
            >
              Recover Console
            </button>
          </div>
        </main>
      )
    }
    return this.props.children
  }
}
