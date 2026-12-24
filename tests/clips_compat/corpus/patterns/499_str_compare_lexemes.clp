;; `str-compare` in a field constraint takes SYMBOLs, STRINGs and INSTANCE-NAMEs.
(deffacts seed (s foo) (t "foo") (b bar) (i [foo]))
(defrule r1 (declare (salience 20)) (s ?x) (b ?y&:(> (str-compare ?x ?y) 0)) => (printout t "r1" crlf))
(defrule r2 (declare (salience 19)) (s ?x) (t ?y&:(= 0 (str-compare ?x ?y))) => (printout t "r2" crlf))
(defrule r3 (declare (salience 18)) (s ?x) (t ?y&:(<> (str-compare ?x ?y) 0)) => (printout t "r3" crlf))
(defrule r4 (declare (salience 17)) (s ?x) (i ?y&:(>= (str-compare ?x ?y) 0)) => (printout t "r4" crlf))
(defrule n1 (declare (salience 16)) (s ?x) (not (b ?y&:(> (str-compare ?x ?y) 0))) => (printout t "n1" crlf))
(defrule n2 (declare (salience 15)) (s ?x) (not (t ?y&:(= 0 (str-compare ?x ?y)))) => (printout t "n2" crlf))
(defrule n3 (declare (salience 14)) (s ?x) (not (t ?y&:(<> (str-compare ?x ?y) 0))) => (printout t "n3" crlf))
