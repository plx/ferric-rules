; A variable's name may hold several colons, digits after a colon, or end in one.
(deftemplate p (slot n) (multislot m))
(deffacts d (a 5 6) (a 6 0) (b 6) (c 1 2) (e 8 b) (p (n 4) (m x y)))
(defrule r1 (declare (salience 9)) (a ?x:n:m ?x:1) (b ?x:1&~?x:n:m) (test (> ?x:1 ?x:n:m)) =>
  (printout t "r1 " ?x:n:m " " ?x:1 crlf))
(defrule r2 (declare (salience 8)) (a ?x:n:m ?) (b ?x:n:m) => (printout t "r2" crlf))
(defrule r3 (declare (salience 7)) (c $?z::n) =>
  (bind ?w: (length$ ?z::n))
  (bind $?w:-2 (create$ ?w: $?z::n))
  (printout t "r3 " ?w: " " $?w:-2 crlf))
(defrule r4 (declare (salience 6)) (e ?q: b) => (printout t "r4 " ?q: crlf))
(defrule r5 (declare (salience 5)) (p (n ?q:n:m&:(> ?q:n:m 3)) (m $?q:1)) =>
  (do-for-fact ((?q p)) (= ?q:n 4) (printout t "r5 " ?q:n ?q:m $?q:m))
  (printout t " " ?q:n:m $?q:1 crlf))
