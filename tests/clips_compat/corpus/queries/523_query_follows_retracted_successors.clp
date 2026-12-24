; The next fact can be retracted too, also by a query within the body.
(deffacts d (n 1) (n 2) (n 3) (n 4) (m 1) (m 2))
(defglobal ?*new* = 10)
(deffunction value (?f) (nth$ 1 (fact-slot-value ?f implied)))
(deffunction add (?relation)
   (bind ?*new* (+ ?*new* 1))
   (assert-string (str-cat "(" ?relation " " ?*new* ")")))
(defrule middle (declare (salience 2)) =>
   (do-for-all-facts ((?f n)) (< (value ?f) 20)
      (printout t (value ?f) " ")
      (if (= (value ?f) 1) then
         (retract ?f)
         (do-for-all-facts ((?g n)) (< (value ?g) 4) (retract ?g))))
   (printout t crlf))
(defrule all-gone (declare (salience 1)) =>
   (do-for-all-facts ((?f n)) TRUE
      (printout t (value ?f) " ")
      (do-for-all-facts ((?g n)) TRUE (retract ?g))
      (add n))
   (printout t crlf))
(defrule left =>
   (do-for-all-facts ((?f n)) TRUE (printout t (value ?f) " "))
   (printout t crlf))
