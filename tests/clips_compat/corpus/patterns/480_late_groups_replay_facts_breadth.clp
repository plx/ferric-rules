; New subnetworks see their facts in the order of assertion.
(defrule start (declare (salience 10)) (go) =>
  (set-strategy breadth)
  (build "(defrule n1 (r ?x) (not (and (s ?x) (t ?))) => (printout t \"n1 \" ?x crlf))")
  (build "(defrule e1 (r ?x) (exists (s ?) (t ?)) => (printout t \"e1 \" ?x crlf))")
  (build "(defrule n2 (r ?x) (not (s ?x)) (t ?y) => (printout t \"n2 \" ?x ?y crlf))")
  (build "(defrule e2 (exists (s ?) (not (u ?))) (t ?y) => (printout t \"e2 \" ?y crlf))"))
(defrule old (r ?x) (t ?y) => (printout t "old " ?x ?y crlf))
(deffacts d (go) (r 1) (t 1) (r 2) (s 2) (r 3) (t 2))
