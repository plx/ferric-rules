; If the condition of a query or the templates of a member expand to nothing, CLIPS
; takes the next template for the condition, or drops the member.
(deftemplate a (slot v))
(deftemplate b (slot v))
(defglobal ?*none* = (create$))
(deffunction values ($?facts) (bind ?r (create$)) (progn$ (?f ?facts) (bind ?r ?r (fact-slot-value ?f v))) ?r)
(deffacts start (a (v 1)) (b (v 2)) (a (v 3)) (b (v 4)))
(defrule condition
   (declare (salience 1))
   =>
   (printout t (values (expand$ (find-all-facts ((?f a b)) $?*none*))) (any-factp ((?f a b)) $?*none*) crlf)
   (do-for-all-facts ((?f a b)) $?*none* (printout t ?f:v crlf))
   (printout t (any-factp ((?f a)) $?*none*) crlf))
(defrule member
   =>
   (printout t (length$ (find-all-facts ((?f $?*none*) (?g a)) TRUE)) (any-factp ((?f a) (?g $?*none*)) TRUE) crlf)
   (printout t (find-all-facts ((?f $?*none*)) TRUE) crlf))
