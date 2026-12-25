; An error ends the evaluation of later matches, but a result that a group has
; already found holds every match if the group reads no variable from outside.
(deffunction above (?a ?b) (> ?a ?b))
(defrule some
  (q ?n) (p) (exists (a ?y) (b ?z) (test (above ?z ?y))) => (printout t "some " ?n crlf))
(defrule none
  (q ?n) (p) (not (and (a ?y) (b ?z) (test (above ?z ?y)))) => (printout t "none " ?n crlf))
(deffacts d (q 1) (q 2) (q 3) (a 1) (b 2) (b n/a))
