import React from 'react';
import { Button } from './Button';

describe('Button', () => {
  it('renders its label', () => {
    cy.mount(<Button>Save</Button>);
    cy.contains('button', 'Save').should('be.visible');
  });
});
