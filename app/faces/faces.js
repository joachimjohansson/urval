// URVAL-FACES-BUILD
// Ansiktsförslag. Läggs in i fönstret bara av det egna bygget (feature `faces`); den raden ovan stoppar publicering.
(() => {
  const button = document.createElement('button');
  button.id = 'faces';
  button.className = 'link';
  button.textContent = 'Ansikten: av';
  document.getElementById('sharp').after(button);
})();
