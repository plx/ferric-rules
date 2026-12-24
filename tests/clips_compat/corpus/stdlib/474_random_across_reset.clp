; The activations that a reset creates continue the stream.
(deffacts items (item 1) (item 2) (go))
(defrule take
  (item ?n)
  =>
  (printout t "item " ?n " " (random 1 1000) crlf))
(defrule finish
  (declare (salience -10))
  (go)
  =>
  (seed 42))
(defrule start
  (declare (salience 10))
  (go)
  =>
  (printout t "start" crlf))
