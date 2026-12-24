; ?current-argument is the argument that a method query tests.
(deftemplate limit (slot n))
(deffacts d (limit (n 3)))
(defmethod q ((?x INTEGER (> ?current-argument 1))) big)
(defmethod q ((?x INTEGER)) small)
(defmethod pair ((?a INTEGER (> ?current-argument ?b)) (?b INTEGER (> ?current-argument 1))) descending)
(defmethod pair (?a ?b) other)
(defmethod own ((?current-argument INTEGER) (?b INTEGER (= ?current-argument 9))) (create$ ?current-argument ?b))
(defmethod known ((?x INTEGER (any-factp ((?f limit)) (= ?f:n ?current-argument)))) limit)
(defmethod known (?x) no)
(defrule r =>
  (printout t (q 5) " " (q 1) crlf)
  (printout t (pair 3 2) " " (pair 2 3) " " (pair 1 0) crlf)
  (printout t (own 3 9) " " (known 3) " " (known 4) crlf))
