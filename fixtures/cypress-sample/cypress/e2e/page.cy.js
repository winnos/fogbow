context('sample page', () => {
  beforeEach(() => cy.visit('index.html'));

  specify('shows the heading', () => {
    cy.get('h1').should('have.text', 'Cypress sample');
  });

  it('has a deliberately wrong title', () => {
    expect(document.title).to.equal('Wrong title');
  });
});
