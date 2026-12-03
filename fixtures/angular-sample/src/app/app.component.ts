import { Component } from '@angular/core'
import { HeroComponent } from './hero.component'

@Component({
  selector: 'app-root',
  imports: [HeroComponent],
  template: `
    <h1>{{ title }}</h1>
    <app-hero />
  `,
})
export class AppComponent {
  title = 'Tempest Angular sample'
}
