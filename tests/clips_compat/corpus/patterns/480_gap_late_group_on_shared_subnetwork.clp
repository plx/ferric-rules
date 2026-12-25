; Both sides of the new joins are there already. CLIPS leaves out the results.
(defrule start (declare (salience 10)) (go) =>
  (build "(defrule n1 (item ?x) (not (and (a) (b))) => (printout t \"n1 \" ?x crlf))")
  (build "(defrule e1 (item ?x) (exists (a) (b)) => (printout t \"e1 \" ?x crlf))"))
(defrule old (item ?x) (a) (b) => (printout t "old " ?x crlf))
(deffacts f (go) (item 1) (a) (b))
